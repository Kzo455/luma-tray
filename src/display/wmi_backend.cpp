#include "display/wmi_backend.h"

#include "core/types.h"

#include <algorithm>
#include <cwctype>

namespace luma {
namespace {

std::wstring NormalizePnpSegment(std::wstring s, bool stripWmiInstanceSuffix) {
    for (wchar_t& ch : s) {
        if (ch == L'#') ch = L'\\';
        ch = static_cast<wchar_t>(std::towlower(ch));
    }
    if (s.rfind(L"\\\\?\\", 0) == 0) {
        s.erase(0, 4);
    }
    // Strip trailing \{guid} from devicePath
    const auto bracePos = s.find(L"\\{");
    if (bracePos != std::wstring::npos) {
        s.resize(bracePos);
    }
    while (!s.empty() && s.back() == L'\\') {
        s.pop_back();
    }
    // Strip trailing _0 suffix from WMI InstanceName only (never from DisplayConfig devicePath)
    if (stripWmiInstanceSuffix) {
        const auto underPos = s.rfind(L'_');
        if (underPos != std::wstring::npos && underPos + 1 < s.size()) {
            bool allDigits = true;
            for (size_t i = underPos + 1; i < s.size(); ++i) {
                if (!std::iswdigit(s[i])) {
                    allDigits = false;
                    break;
                }
            }
            if (allDigits) {
                s.resize(underPos);
            }
        }
    }
    return s;
}

int VariantToBrightness(const VARIANT& v) {
    switch (v.vt) {
        case VT_UI1: return static_cast<int>(v.bVal);
        case VT_I1:  return static_cast<int>(v.cVal);
        case VT_I2:  return static_cast<int>(v.iVal);
        case VT_UI2: return static_cast<int>(v.uiVal);
        case VT_I4:  return static_cast<int>(v.lVal);
        case VT_UI4: return static_cast<int>(v.ulVal);
        default:     return -1;
    }
}

} // namespace

std::wstring WmiBackend::DecodeUint16SafeArray(const VARIANT& v) {
    if ((v.vt & VT_ARRAY) == 0 || v.parray == nullptr) {
        return {};
    }
    LONG lower = 0;
    LONG upper = -1;
    if (FAILED(SafeArrayGetLBound(v.parray, 1, &lower)) ||
        FAILED(SafeArrayGetUBound(v.parray, 1, &upper)) ||
        lower > upper) {
        return {};
    }

    VARTYPE elemVt = VT_EMPTY;
    if (FAILED(SafeArrayGetVartype(v.parray, &elemVt)) || elemVt == VT_EMPTY) {
        elemVt = static_cast<VARTYPE>(v.vt & VT_TYPEMASK);
    }
    const UINT elemSize = SafeArrayGetElemsize(v.parray);

    std::wstring out;
    for (LONG i = lower; i <= upper; ++i) {
        uint32_t code = 0;
        HRESULT hr = E_FAIL;
        if (elemVt == VT_I4 || elemVt == VT_INT || (elemVt == VT_EMPTY && elemSize == sizeof(LONG))) {
            LONG val = 0;
            hr = SafeArrayGetElement(v.parray, &i, &val);
            if (SUCCEEDED(hr) && val > 0 && val <= 0xFFFF) {
                code = static_cast<uint32_t>(val);
            }
        } else if (elemVt == VT_UI4 || elemVt == VT_UINT) {
            ULONG val = 0;
            hr = SafeArrayGetElement(v.parray, &i, &val);
            if (SUCCEEDED(hr) && val > 0 && val <= 0xFFFFu) {
                code = static_cast<uint32_t>(val);
            }
        } else if (elemVt == VT_I2) {
            SHORT val = 0;
            hr = SafeArrayGetElement(v.parray, &i, &val);
            if (SUCCEEDED(hr) && val > 0) {
                code = static_cast<uint32_t>(static_cast<USHORT>(val));
            }
        } else if (elemVt == VT_UI2 || (elemVt == VT_EMPTY && elemSize == sizeof(USHORT))) {
            USHORT val = 0;
            hr = SafeArrayGetElement(v.parray, &i, &val);
            if (SUCCEEDED(hr) && val > 0) {
                code = static_cast<uint32_t>(val);
            }
        } else if (elemVt == VT_UI1 || (elemVt == VT_EMPTY && elemSize == sizeof(BYTE))) {
            BYTE val = 0;
            hr = SafeArrayGetElement(v.parray, &i, &val);
            if (SUCCEEDED(hr) && val > 0) {
                code = static_cast<uint32_t>(val);
            }
        } else if (elemVt == VT_I1) {
            signed char val = 0;
            hr = SafeArrayGetElement(v.parray, &i, &val);
            if (SUCCEEDED(hr) && val > 0) {
                code = static_cast<uint32_t>(static_cast<unsigned char>(val));
            }
        }

        if (SUCCEEDED(hr) && code != 0) {
            out.push_back(static_cast<wchar_t>(code));
        }
    }

    while (!out.empty() && (out.back() == L'\0' || std::iswspace(out.back()))) {
        out.pop_back();
    }
    return out;
}

bool WmiBackend::MatchesDevicePath(const std::wstring& wmiInstanceName, const std::wstring& devicePath) {
    if (wmiInstanceName.empty() || devicePath.empty()) return false;
    const std::wstring normWmi = NormalizePnpSegment(wmiInstanceName, true);
    const std::wstring normDev = NormalizePnpSegment(devicePath, false);
    if (normWmi.empty() || normDev.empty()) return false;
    return normWmi == normDev;
}

void WmiBackend::Reset() {
    services_.Reset();
}

bool WmiBackend::EnsureConnected() {
    if (services_) return true;

    ComPtr<IWbemLocator> locator;
    HRESULT hr = CoCreateInstance(
        CLSID_WbemLocator,
        nullptr,
        CLSCTX_INPROC_SERVER,
        IID_IWbemLocator,
        locator.ReleaseAndVoidAddressOf());
    if (FAILED(hr) || !locator) {
        return false;
    }

    BstrGuard ns(L"ROOT\\WMI");
    hr = locator->ConnectServer(
        ns.Get(),
        nullptr,
        nullptr,
        nullptr,
        0,
        nullptr,
        nullptr,
        services_.ReleaseAndGetAddressOf());
    if (FAILED(hr) || !services_) {
        services_.Reset();
        return false;
    }

    hr = CoSetProxyBlanket(
        services_.Get(),
        RPC_C_AUTHN_WINNT,
        RPC_C_AUTHZ_NONE,
        nullptr,
        RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_IMP_LEVEL_IMPERSONATE,
        nullptr,
        EOAC_NONE);
    if (FAILED(hr)) {
        services_.Reset();
        return false;
    }

    return true;
}

std::vector<WmiMonitorEntry> WmiBackend::Enumerate() {
    std::vector<WmiMonitorEntry> entries;
    if (!EnsureConnected()) return entries;

    ComPtr<IEnumWbemClassObject> enumerator;
    BstrGuard wql(L"WQL");
    BstrGuard query(L"SELECT InstanceName, CurrentBrightness, Active FROM WmiMonitorBrightness");
    HRESULT hr = services_->ExecQuery(
        wql.Get(),
        query.Get(),
        WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
        nullptr,
        enumerator.ReleaseAndGetAddressOf());
    if (FAILED(hr) || !enumerator) {
        Reset();
        return entries;
    }

    while (true) {
        ComPtr<IWbemClassObject> obj;
        ULONG returned = 0;
        hr = enumerator->Next(WBEM_INFINITE, 1, obj.ReleaseAndGetAddressOf(), &returned);
        if (FAILED(hr) || returned == 0 || !obj) {
            break;
        }

        VariantGuard vActive;
        if (SUCCEEDED(obj->Get(L"Active", 0, vActive.Put(), nullptr, nullptr)) &&
            vActive.Get().vt == VT_BOOL && vActive.Get().boolVal == VARIANT_FALSE) {
            continue;
        }

        VariantGuard vName;
        if (FAILED(obj->Get(L"InstanceName", 0, vName.Put(), nullptr, nullptr)) ||
            vName.Get().vt != VT_BSTR || !vName.Get().bstrVal) {
            continue;
        }

        VariantGuard vBright;
        int pct = 50;
        if (SUCCEEDED(obj->Get(L"CurrentBrightness", 0, vBright.Put(), nullptr, nullptr))) {
            const int parsed = VariantToBrightness(vBright.Get());
            if (parsed >= 0) {
                pct = ClampBrightness(parsed, 0, 100);
            }
        }

        entries.push_back({vName.Get().bstrVal, pct});
    }

    return entries;
}

std::vector<WmiMonitorNameEntry> WmiBackend::EnumerateFriendlyNames() {
    std::vector<WmiMonitorNameEntry> entries;
    if (!EnsureConnected()) return entries;

    ComPtr<IEnumWbemClassObject> enumerator;
    BstrGuard wql(L"WQL");
    BstrGuard query(L"SELECT InstanceName, UserFriendlyName FROM WmiMonitorID");
    HRESULT hr = services_->ExecQuery(
        wql.Get(),
        query.Get(),
        WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
        nullptr,
        enumerator.ReleaseAndGetAddressOf());
    if (FAILED(hr) || !enumerator) {
        return entries;
    }

    while (true) {
        ComPtr<IWbemClassObject> obj;
        ULONG returned = 0;
        hr = enumerator->Next(2000, 1, obj.ReleaseAndGetAddressOf(), &returned);
        if (FAILED(hr) || returned == 0 || !obj) {
            break;
        }

        VariantGuard vInst;
        if (FAILED(obj->Get(L"InstanceName", 0, vInst.Put(), nullptr, nullptr)) ||
            vInst.Get().vt != VT_BSTR || !vInst.Get().bstrVal) {
            continue;
        }

        VariantGuard vFriendly;
        if (SUCCEEDED(obj->Get(L"UserFriendlyName", 0, vFriendly.Put(), nullptr, nullptr))) {
            std::wstring name = DecodeUint16SafeArray(vFriendly.Get());
            if (!name.empty()) {
                entries.push_back({vInst.Get().bstrVal, std::move(name)});
            }
        }
    }

    return entries;
}

bool WmiBackend::GetBrightness(const std::wstring& instanceName, int& outBrightness) {
    auto list = Enumerate();
    for (const auto& e : list) {
        if (e.instanceName == instanceName) {
            outBrightness = e.currentBrightness;
            return true;
        }
    }
    return false;
}

bool WmiBackend::SetBrightness(const std::wstring& instanceName, int brightness) {
    if (instanceName.empty()) return false;
    const int clamped = ClampBrightness(brightness, 0, 100);

    for (int attempt = 0; attempt < 2; ++attempt) {
        if (!EnsureConnected()) return false;

        ComPtr<IEnumWbemClassObject> enumerator;
        BstrGuard wql(L"WQL");
        BstrGuard query(L"SELECT InstanceName, __PATH FROM WmiMonitorBrightnessMethods");
        HRESULT hr = services_->ExecQuery(
            wql.Get(),
            query.Get(),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            nullptr,
            enumerator.ReleaseAndGetAddressOf());
        if (FAILED(hr) || !enumerator) {
            Reset();
            continue;
        }

        std::wstring targetPath;
        while (true) {
            ComPtr<IWbemClassObject> obj;
            ULONG returned = 0;
            hr = enumerator->Next(WBEM_INFINITE, 1, obj.ReleaseAndGetAddressOf(), &returned);
            if (FAILED(hr) || returned == 0 || !obj) break;

            VariantGuard vName;
            if (FAILED(obj->Get(L"InstanceName", 0, vName.Put(), nullptr, nullptr)) ||
                vName.Get().vt != VT_BSTR || !vName.Get().bstrVal) {
                continue;
            }
            if (instanceName == vName.Get().bstrVal) {
                VariantGuard vPath;
                if (SUCCEEDED(obj->Get(L"__PATH", 0, vPath.Put(), nullptr, nullptr)) &&
                    vPath.Get().vt == VT_BSTR && vPath.Get().bstrVal) {
                    targetPath = vPath.Get().bstrVal;
                }
                break;
            }
        }

        if (targetPath.empty()) {
            return false;
        }

        ComPtr<IWbemClassObject> cls;
        BstrGuard clsName(L"WmiMonitorBrightnessMethods");
        hr = services_->GetObject(clsName.Get(), 0, nullptr, cls.ReleaseAndGetAddressOf(), nullptr);
        if (FAILED(hr) || !cls) {
            Reset();
            continue;
        }

        ComPtr<IWbemClassObject> inParamsDef;
        BstrGuard methodName(L"WmiSetBrightness");
        hr = cls->GetMethod(methodName.Get(), 0, inParamsDef.ReleaseAndGetAddressOf(), nullptr);
        if (FAILED(hr) || !inParamsDef) {
            return false;
        }

        ComPtr<IWbemClassObject> inInst;
        hr = inParamsDef->SpawnInstance(0, inInst.ReleaseAndGetAddressOf());
        if (FAILED(hr) || !inInst) {
            return false;
        }

        VariantGuard vTimeout;
        vTimeout.Get().vt = VT_I4;
        vTimeout.Get().lVal = 0;
        inInst->Put(L"Timeout", 0, &vTimeout.Get(), 0);

        VariantGuard vBright;
        vBright.Get().vt = VT_UI1;
        vBright.Get().bVal = static_cast<BYTE>(clamped);
        inInst->Put(L"Brightness", 0, &vBright.Get(), 0);

        BstrGuard objPath(targetPath.c_str());
        ComPtr<IWbemClassObject> outParams;
        hr = services_->ExecMethod(
            objPath.Get(),
            methodName.Get(),
            0,
            nullptr,
            inInst.Get(),
            outParams.ReleaseAndGetAddressOf(),
            nullptr);
        if (SUCCEEDED(hr)) {
            return true;
        }
        Reset();
    }

    return false;
}

} // namespace luma
