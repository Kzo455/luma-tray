#include "input/hid_listener.h"

#include "core/config.h"

#include <hidsdi.h>

#include <algorithm>
#include <cmath>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <set>
#include <sstream>

namespace luma {
namespace {

HidAction InvertAction(HidAction a) noexcept {
    if (a == HidAction::BrightnessUp) return HidAction::BrightnessDown;
    if (a == HidAction::BrightnessDown) return HidAction::BrightnessUp;
    return HidAction::None;
}

} // namespace

void HidInputProcessor::SetBindings(std::vector<HidBinding> bindings) {
    bindings_ = std::move(bindings);
}

const HidBinding* HidInputProcessor::MatchBinding(uint16_t usagePage, uint16_t usage, uint16_t vid, uint16_t pid) const noexcept {
    const HidBinding* wildcardMatch = nullptr;
    for (const auto& b : bindings_) {
        if (b.usagePage != usagePage || b.usage != usage || b.action == HidAction::None) {
            continue;
        }
        const bool vidMatch = (b.vendorId == 0 || b.vendorId == vid);
        const bool pidMatch = (b.productId == 0 || b.productId == pid);
        if (!vidMatch || !pidMatch) {
            continue;
        }
        if (b.vendorId != 0 || b.productId != 0) {
            return &b; // Specific device binding takes priority
        }
        if (!wildcardMatch) {
            wildcardMatch = &b;
        }
    }
    return wildcardMatch;
}

std::vector<HidTriggeredAction> HidInputProcessor::ProcessReport(
    const HidDeviceReport& report,
    uint64_t nowMs,
    std::vector<HidInspectorLogEntry>* outInspectorLogs)
{
    std::vector<HidTriggeredAction> actions;

    bool hasAnyButtonEvent = false;
    bool heldButtonStillPressed = false;
    const uint64_t holdKey = MakeHoldKey(report.deviceKey, report.reportId);
    auto existingHeldIt = heldDevices_.find(holdKey);

    for (const auto& ev : report.events) {
        if (ev.isButton) {
            hasAnyButtonEvent = true;
            if (!ev.isPressed) continue;

            if (inspectorEnabled_ && outInspectorLogs) {
                outInspectorLogs->push_back({
                    report.vendorId,
                    report.productId,
                    ev.usagePage,
                    ev.usage,
                    1,
                    true,
                    true,
                    report.deviceName
                });
            }

            if (existingHeldIt != heldDevices_.end() &&
                existingHeldIt->second.usagePage == ev.usagePage &&
                existingHeldIt->second.usage == ev.usage) {
                heldButtonStillPressed = true;
                continue;
            }

            const HidBinding* b = MatchBinding(ev.usagePage, ev.usage, report.vendorId, report.productId);
            if (b && b->mode == HidValueMode::Button) {
                actions.push_back({b->action, b->stepOverride, false, 0});

                HeldState hs{};
                hs.deviceKey = report.deviceKey;
                hs.reportId = report.reportId;
                hs.usagePage = ev.usagePage;
                hs.usage = ev.usage;
                hs.action = b->action;
                hs.stepOverride = b->stepOverride;
                hs.pressStartMs = nowMs;
                hs.nextRepeatMs = nowMs + kInitialRepeatDelayMs;
                heldDevices_[holdKey] = hs;
                existingHeldIt = heldDevices_.find(holdKey);
                heldButtonStillPressed = true;
            }
        } else {
            if (inspectorEnabled_ && ev.value != 0 && outInspectorLogs) {
                outInspectorLogs->push_back({
                    report.vendorId,
                    report.productId,
                    ev.usagePage,
                    ev.usage,
                    ev.value,
                    false,
                    false,
                    report.deviceName
                });
            }

            const HidBinding* b = MatchBinding(ev.usagePage, ev.usage, report.vendorId, report.productId);
            if (!b) continue;

            if (b->mode == HidValueMode::RelativeDelta && ev.value != 0) {
                const HidAction act = (ev.value > 0) ? b->action : InvertAction(b->action);
                const int count = std::clamp(std::abs(ev.value), 1, 5);
                for (int i = 0; i < count; ++i) {
                    actions.push_back({act, b->stepOverride, false, 0});
                }
            } else if (b->mode == HidValueMode::AbsoluteValue) {
                int pct = 50;
                if (ev.logicalMax > ev.logicalMin) {
                    const double ratio = static_cast<double>(ev.value - ev.logicalMin) /
                                         static_cast<double>(ev.logicalMax - ev.logicalMin);
                    pct = ClampBrightness(static_cast<int>(std::lround(ratio * 100.0)), 0, 100);
                } else {
                    pct = ClampBrightness(ev.value, 0, 100);
                }
                actions.push_back({b->action, 0, true, pct});
            }
        }
    }

    // If no pressed matching button was in this button-capable report, release held state for this device
    if (!heldButtonStillPressed && existingHeldIt != heldDevices_.end()) {
        // Release when this report carried button state (button events, empty report, or button-capable reportId)
        if (hasAnyButtonEvent || report.events.empty() || report.includesButtonState) {
            heldDevices_.erase(existingHeldIt);
        }
    }

    return actions;
}

std::vector<HidTriggeredAction> HidInputProcessor::TickRepeat(uint64_t nowMs) {
    std::vector<HidTriggeredAction> actions;
    for (auto it = heldDevices_.begin(); it != heldDevices_.end(); ) {
        auto& hs = it->second;
        if (nowMs >= hs.pressStartMs && (nowMs - hs.pressStartMs) >= kMaxHoldDurationMs) {
            it = heldDevices_.erase(it);
            continue;
        }
        if (nowMs >= hs.nextRepeatMs) {
            actions.push_back({hs.action, hs.stepOverride, false, 0});
            hs.nextRepeatMs = nowMs + kRepeatIntervalMs;
        }
        ++it;
    }
    return actions;
}

void HidInputProcessor::RemoveDevice(uintptr_t deviceKey) {
    for (auto it = heldDevices_.begin(); it != heldDevices_.end(); ) {
        if (it->second.deviceKey == deviceKey) {
            it = heldDevices_.erase(it);
        } else {
            ++it;
        }
    }
}

void HidInputProcessor::ClearHeld() {
    heldDevices_.clear();
}

int32_t HidListener::DecodeRawUsageValue(uint32_t rawVal, int32_t logicalMin, uint16_t bitSize) noexcept {
    if (logicalMin < 0 && bitSize > 0 && bitSize < 32) {
        const uint32_t shift = static_cast<uint32_t>(bitSize);
        const uint32_t signBit = 1u << (shift - 1u);
        if ((rawVal & signBit) != 0) {
            return static_cast<int32_t>(rawVal | (~0u << shift));
        }
    }
    return static_cast<int32_t>(rawVal);
}

HidListener::~HidListener() {
    Shutdown();
}

bool HidListener::Initialize(HWND hwnd, const AppConfig& config, ActionCallback onAction, InspectorCallback onInspector) {
    hwnd_ = hwnd;
    onAction_ = std::move(onAction);
    onInspector_ = std::move(onInspector);
    inspectorLogPath_ = ConfigManager::GetInspectorLogPath();
    inspectorDirCreated_ = false;
    processor_.SetBindings(config.hidBindings);
    processor_.SetInspectorEnabled(config.hidInspector);
    initialized_ = true;
    return RegisterDevices();
}

void HidListener::UnregisterDevices() noexcept {
    if (hwnd_ && !registeredDevices_.empty()) {
        for (const auto& reg : registeredDevices_) {
            RAWINPUTDEVICE rid{};
            rid.usUsagePage = reg.usagePage;
            rid.usUsage = reg.usage;
            rid.dwFlags = RIDEV_REMOVE | (reg.pageOnly ? RIDEV_PAGEONLY : 0u);
            rid.hwndTarget = nullptr;
            RegisterRawInputDevices(&rid, 1, sizeof(RAWINPUTDEVICE));
        }
    }
    registeredDevices_.clear();
}

void HidListener::Shutdown() noexcept {
    if (!initialized_) return;
    if (timerActive_ && hwnd_ && IsWindow(hwnd_)) {
        KillTimer(hwnd_, kRepeatTimerId);
        timerActive_ = false;
    }
    UnregisterDevices();
    deviceCache_.clear();
    processor_.ClearHeld();
    hwnd_ = nullptr;
    onAction_ = nullptr;
    onInspector_ = nullptr;
    initialized_ = false;
}

void HidListener::UpdateConfig(const AppConfig& config) {
    processor_.SetBindings(config.hidBindings);
    processor_.SetInspectorEnabled(config.hidInspector);
    if (initialized_) {
        RegisterDevices();
    }
}

bool HidListener::RegisterDevices() {
    if (!hwnd_) return false;

    UnregisterDevices();

    std::set<uint16_t> pageOnlyPages;
    std::set<std::pair<uint16_t, uint16_t>> specificUsages;
    std::set<uint16_t> boundPages;

    if (processor_.InspectorEnabled()) {
        pageOnlyPages.insert(0x0C);
    } else {
        specificUsages.insert({0x0C, 0x01}); // Consumer Control
    }

    for (const auto& b : processor_.Bindings()) {
        if (b.usagePage == 0) continue;
        boundPages.insert(b.usagePage);
        if (b.usagePage == 0x01) {
            // Never register RIDEV_PAGEONLY on Generic Desktop (0x01) because that subscribes
            // to all mouse (0x02) & keyboard (0x06) WM_INPUT traffic globally.
            if (b.usage != 0 && b.usage != 0x02 && b.usage != 0x06) {
                specificUsages.insert({b.usagePage, b.usage});
            }
        } else {
            pageOnlyPages.insert(b.usagePage);
        }
    }

    // In Inspector mode, register connected non-mouse/keyboard/touchpad/sensor HID pages
    if (processor_.InspectorEnabled()) {
        UINT numDevices = 0;
        if (GetRawInputDeviceList(nullptr, &numDevices, sizeof(RAWINPUTDEVICELIST)) == 0 && numDevices > 0) {
            std::vector<RAWINPUTDEVICELIST> devList(numDevices);
            if (GetRawInputDeviceList(devList.data(), &numDevices, sizeof(RAWINPUTDEVICELIST)) != static_cast<UINT>(-1)) {
                for (UINT i = 0; i < numDevices; ++i) {
                    if (devList[i].dwType != RIM_TYPEHID) continue;
                    RID_DEVICE_INFO rdi{};
                    rdi.cbSize = sizeof(rdi);
                    UINT sz = sizeof(rdi);
                    if (GetRawInputDeviceInfoW(devList[i].hDevice, RIDI_DEVICEINFO, &rdi, &sz) != static_cast<UINT>(-1)) {
                        const uint16_t up = rdi.hid.usUsagePage;
                        const uint16_t u = rdi.hid.usUsage;
                        if (up == 0) continue;
                        if (up == 0x01) {
                            if (u != 0 && u != 0x02 && u != 0x06) {
                                specificUsages.insert({up, u});
                            }
                            continue;
                        }
                        // Skip noisy Digitizer/Touchpad (0x0D) and Sensor (0x20) pages unless explicitly bound
                        if ((up == 0x0D || up == 0x20) && boundPages.find(up) == boundPages.end()) {
                            continue;
                        }
                        pageOnlyPages.insert(up);
                    }
                }
            }
        }
    }

    std::vector<RAWINPUTDEVICE> rids;
    std::vector<RegisteredDevice> pendingRegs;
    for (uint16_t page : pageOnlyPages) {
        RAWINPUTDEVICE rid{};
        rid.usUsagePage = page;
        rid.usUsage = 0x00;
        rid.dwFlags = RIDEV_PAGEONLY | RIDEV_INPUTSINK | RIDEV_DEVNOTIFY;
        rid.hwndTarget = hwnd_;
        rids.push_back(rid);
        pendingRegs.push_back({page, 0x00, true});
    }
    for (const auto& [page, usage] : specificUsages) {
        if (pageOnlyPages.find(page) != pageOnlyPages.end()) {
            continue;
        }
        RAWINPUTDEVICE rid{};
        rid.usUsagePage = page;
        rid.usUsage = usage;
        rid.dwFlags = RIDEV_INPUTSINK | RIDEV_DEVNOTIFY;
        rid.hwndTarget = hwnd_;
        rids.push_back(rid);
        pendingRegs.push_back({page, usage, false});
    }

    bool anyOk = false;
    for (size_t i = 0; i < rids.size(); ++i) {
        if (RegisterRawInputDevices(&rids[i], 1, sizeof(RAWINPUTDEVICE))) {
            registeredDevices_.push_back(pendingRegs[i]);
            anyOk = true;
        }
    }
    return anyOk;
}

const HidListener::CachedDeviceInfo* HidListener::GetOrCacheDevice(HANDLE hDevice) {
    if (!hDevice) return nullptr;
    if (auto it = deviceCache_.find(hDevice); it != deviceCache_.end()) {
        return it->second.valid ? &it->second : nullptr;
    }

    CachedDeviceInfo info{};

    RID_DEVICE_INFO rdi{};
    rdi.cbSize = sizeof(rdi);
    UINT rdiSize = sizeof(rdi);
    if (GetRawInputDeviceInfoW(hDevice, RIDI_DEVICEINFO, &rdi, &rdiSize) != static_cast<UINT>(-1) &&
        rdi.dwType == RIM_TYPEHID) {
        info.vendorId = static_cast<uint16_t>(rdi.hid.dwVendorId & 0xFFFFu);
        info.productId = static_cast<uint16_t>(rdi.hid.dwProductId & 0xFFFFu);
    }

    UINT nameLen = 0;
    if (GetRawInputDeviceInfoW(hDevice, RIDI_DEVICENAME, nullptr, &nameLen) == 0 && nameLen > 0) {
        std::wstring name(nameLen, L'\0');
        if (GetRawInputDeviceInfoW(hDevice, RIDI_DEVICENAME, name.data(), &nameLen) != static_cast<UINT>(-1)) {
            while (!name.empty() && name.back() == L'\0') name.pop_back();
            info.deviceName = std::move(name);
        }
    }

    UINT ppdSize = 0;
    if (GetRawInputDeviceInfoW(hDevice, RIDI_PREPARSEDDATA, nullptr, &ppdSize) != 0 || ppdSize == 0) {
        deviceCache_[hDevice] = std::move(info);
        return nullptr;
    }

    info.preparsedData.resize(ppdSize);
    if (GetRawInputDeviceInfoW(hDevice, RIDI_PREPARSEDDATA, info.preparsedData.data(), &ppdSize) == static_cast<UINT>(-1)) {
        deviceCache_[hDevice] = std::move(info);
        return nullptr;
    }

    auto* ppd = reinterpret_cast<PHIDP_PREPARSED_DATA>(info.preparsedData.data());
    HIDP_CAPS caps{};
    if (HidP_GetCaps(ppd, &caps) != HIDP_STATUS_SUCCESS) {
        deviceCache_[hDevice] = std::move(info);
        return nullptr;
    }

    info.inputReportByteLength = caps.InputReportByteLength;
    info.numButtonCaps = caps.NumberInputButtonCaps;
    info.numValueCaps = caps.NumberInputValueCaps;

    if (info.numButtonCaps > 0) {
        USHORT len = info.numButtonCaps;
        info.buttonCapsRaw.resize(len * sizeof(HIDP_BUTTON_CAPS));
        if (HidP_GetButtonCaps(HidP_Input, reinterpret_cast<PHIDP_BUTTON_CAPS>(info.buttonCapsRaw.data()), &len, ppd) != HIDP_STATUS_SUCCESS) {
            info.numButtonCaps = 0;
            info.buttonCapsRaw.clear();
        } else {
            info.numButtonCaps = len;
            const auto* btnCaps = reinterpret_cast<const HIDP_BUTTON_CAPS*>(info.buttonCapsRaw.data());
            for (uint16_t i = 0; i < len; ++i) {
                if (btnCaps[i].ReportID != 0) {
                    info.usesReportIds = true;
                    break;
                }
            }
        }
    }

    if (info.numValueCaps > 0) {
        USHORT len = info.numValueCaps;
        info.valueCapsRaw.resize(len * sizeof(HIDP_VALUE_CAPS));
        if (HidP_GetValueCaps(HidP_Input, reinterpret_cast<PHIDP_VALUE_CAPS>(info.valueCapsRaw.data()), &len, ppd) != HIDP_STATUS_SUCCESS) {
            info.numValueCaps = 0;
            info.valueCapsRaw.clear();
        } else {
            info.numValueCaps = len;
            if (!info.usesReportIds) {
                const auto* valCaps = reinterpret_cast<const HIDP_VALUE_CAPS*>(info.valueCapsRaw.data());
                for (uint16_t i = 0; i < len; ++i) {
                    if (valCaps[i].ReportID != 0) {
                        info.usesReportIds = true;
                        break;
                    }
                }
            }
        }
    }

    info.valid = true;
    auto [insIt, inserted] = deviceCache_.emplace(hDevice, std::move(info));
    return &insIt->second;
}

bool HidListener::HandleRawInput(LPARAM lParam, uint64_t nowMs) {
    alignas(RAWINPUT) uint8_t stackBuf[128]{};
    std::vector<uint8_t> heapBuf;
    const RAWINPUT* raw = nullptr;

    UINT size = static_cast<UINT>(sizeof(stackBuf));
    const UINT copied = GetRawInputData(
        reinterpret_cast<HRAWINPUT>(lParam),
        RID_INPUT,
        stackBuf,
        &size,
        sizeof(RAWINPUTHEADER));
    if (copied != static_cast<UINT>(-1)) {
        if (copied < sizeof(RAWINPUTHEADER)) {
            return false;
        }
        raw = reinterpret_cast<const RAWINPUT*>(stackBuf);
    } else {
        if (GetLastError() != ERROR_INSUFFICIENT_BUFFER) {
            return false;
        }
        UINT requiredSize = 0;
        if (GetRawInputData(reinterpret_cast<HRAWINPUT>(lParam), RID_INPUT, nullptr, &requiredSize, sizeof(RAWINPUTHEADER)) != 0 ||
            requiredSize < sizeof(RAWINPUTHEADER)) {
            return false;
        }
        heapBuf.resize(requiredSize);
        if (GetRawInputData(reinterpret_cast<HRAWINPUT>(lParam), RID_INPUT, heapBuf.data(), &requiredSize, sizeof(RAWINPUTHEADER)) != requiredSize) {
            return false;
        }
        raw = reinterpret_cast<const RAWINPUT*>(heapBuf.data());
    }

    if (raw->header.dwType != RIM_TYPEHID) {
        return false;
    }

    const CachedDeviceInfo* cached = GetOrCacheDevice(raw->header.hDevice);
    if (!cached) {
        return false;
    }

    auto* ppd = reinterpret_cast<PHIDP_PREPARSED_DATA>(const_cast<uint8_t*>(cached->preparsedData.data()));
    const DWORD count = raw->data.hid.dwCount;
    const DWORD reportSize = raw->data.hid.dwSizeHid;
    const BYTE* rawData = raw->data.hid.bRawData;

    bool handled = false;
    if (reportSize == 0) {
        return false;
    }

    for (DWORD i = 0; i < count; ++i) {
        const BYTE* repPtr = rawData + static_cast<size_t>(i) * static_cast<size_t>(reportSize);

        HidDeviceReport rep{};
        rep.deviceKey = reinterpret_cast<uintptr_t>(raw->header.hDevice);
        rep.reportId = cached->usesReportIds ? repPtr[0] : 0;
        rep.vendorId = cached->vendorId;
        rep.productId = cached->productId;
        rep.deviceName = cached->deviceName;
        rep.includesButtonState = false;

        bool reportHasButtons = false;
        if (cached->numButtonCaps > 0) {
            if (!cached->usesReportIds) {
                reportHasButtons = true;
            } else {
                const auto* btnCaps = reinterpret_cast<const HIDP_BUTTON_CAPS*>(cached->buttonCapsRaw.data());
                for (uint16_t bIdx = 0; bIdx < cached->numButtonCaps; ++bIdx) {
                    if (btnCaps[bIdx].ReportID == 0 || btnCaps[bIdx].ReportID == rep.reportId) {
                        reportHasButtons = true;
                        break;
                    }
                }
            }
        }

        // 1. Read all pressed Button usages across all pages
        ULONG maxUsages = reportHasButtons ? HidP_MaxUsageListLength(HidP_Input, 0, ppd) : 0;
        if (maxUsages > 0) {
            std::vector<USAGE_AND_PAGE> usages(maxUsages);
            ULONG numUsages = maxUsages;
            if (HidP_GetUsagesEx(
                    HidP_Input,
                    0,
                    usages.data(),
                    &numUsages,
                    ppd,
                    reinterpret_cast<PCHAR>(const_cast<BYTE*>(repPtr)),
                    reportSize) == HIDP_STATUS_SUCCESS) {
                rep.includesButtonState = true;
                for (ULONG u = 0; u < numUsages; ++u) {
                    HidUsageEvent ev{};
                    ev.usagePage = usages[u].UsagePage;
                    ev.usage = usages[u].Usage;
                    ev.value = 1;
                    ev.isButton = true;
                    ev.isPressed = true;
                    rep.events.push_back(ev);
                }
            }
        }

        // 2. Read Value usages (rotary encoders, dials, sliders)
        if (cached->numValueCaps > 0) {
            const auto* valCaps = reinterpret_cast<const HIDP_VALUE_CAPS*>(cached->valueCapsRaw.data());
            for (uint16_t vcIdx = 0; vcIdx < cached->numValueCaps; ++vcIdx) {
                const auto& vc = valCaps[vcIdx];
                if (vc.IsRange) continue;
                if (cached->usesReportIds && vc.ReportID != 0 && vc.ReportID != rep.reportId) continue;

                const uint16_t up = vc.UsagePage;
                const uint16_t u = vc.NotRange.Usage;

                // Only read values if inspector is on or a binding exists for this usage
                bool interesting = processor_.InspectorEnabled();
                if (!interesting) {
                    for (const auto& b : processor_.Bindings()) {
                        if (b.usagePage == up && b.usage == u && b.mode != HidValueMode::Button) {
                            interesting = true;
                            break;
                        }
                    }
                }
                if (!interesting) continue;

                LONG scaledVal = 0;
                NTSTATUS st = HidP_GetScaledUsageValue(
                    HidP_Input,
                    up,
                    vc.LinkCollection,
                    u,
                    &scaledVal,
                    ppd,
                    reinterpret_cast<PCHAR>(const_cast<BYTE*>(repPtr)),
                    reportSize);

                if (st == HIDP_STATUS_NULL) {
                    continue;
                }

                if (st != HIDP_STATUS_SUCCESS) {
                    ULONG rawVal = 0;
                    st = HidP_GetUsageValue(
                        HidP_Input,
                        up,
                        vc.LinkCollection,
                        u,
                        &rawVal,
                        ppd,
                        reinterpret_cast<PCHAR>(const_cast<BYTE*>(repPtr)),
                        reportSize);
                    if (st == HIDP_STATUS_SUCCESS) {
                        scaledVal = DecodeRawUsageValue(rawVal, vc.LogicalMin, vc.BitSize);
                    }
                }

                if (st == HIDP_STATUS_SUCCESS) {
                    HidUsageEvent ev{};
                    ev.usagePage = up;
                    ev.usage = u;
                    ev.value = static_cast<int32_t>(scaledVal);
                    ev.logicalMin = vc.LogicalMin;
                    ev.logicalMax = vc.LogicalMax;
                    ev.isButton = false;
                    ev.isPressed = false;
                    rep.events.push_back(ev);
                }
            }
        }

        std::vector<HidInspectorLogEntry> logs;
        auto actions = processor_.ProcessReport(rep, nowMs, processor_.InspectorEnabled() ? &logs : nullptr);

        if (!logs.empty()) {
            AppendInspectorLogs(logs, nowMs);
            if (onInspector_) {
                for (const auto& log : logs) {
                    onInspector_(log);
                }
            }
        }
        for (const auto& act : actions) {
            handled = true;
            if (onAction_) onAction_(act);
        }
    }

    SyncRepeatTimer();
    return handled;
}

void HidListener::HandleDeviceChange(WPARAM wParam, LPARAM lParam) {
    HANDLE hDevice = reinterpret_cast<HANDLE>(lParam);
    if (wParam == GIDC_REMOVAL && hDevice) {
        deviceCache_.erase(hDevice);
        processor_.RemoveDevice(reinterpret_cast<uintptr_t>(hDevice));
        SyncRepeatTimer();
    } else if (wParam == GIDC_ARRIVAL && processor_.InspectorEnabled()) {
        RegisterDevices();
    }
}

void HidListener::HandleTimer(WPARAM timerId, uint64_t nowMs) {
    if (timerId != kRepeatTimerId) return;
    auto actions = processor_.TickRepeat(nowMs);
    for (const auto& act : actions) {
        if (onAction_) onAction_(act);
    }
    SyncRepeatTimer();
}

void HidListener::SyncRepeatTimer() {
    if (!hwnd_ || !IsWindow(hwnd_)) return;
    const bool needTimer = processor_.HasHeldDevices();
    if (needTimer && !timerActive_) {
        SetTimer(hwnd_, kRepeatTimerId, 30, nullptr);
        timerActive_ = true;
    } else if (!needTimer && timerActive_) {
        KillTimer(hwnd_, kRepeatTimerId);
        timerActive_ = false;
    }
}

void HidListener::AppendInspectorLogs(const std::vector<HidInspectorLogEntry>& entries, uint64_t nowMs) {
    if (entries.empty()) return;

    // Rate-limit noisy vendor/sensor HID streams (max 30 entries per 250ms window)
    if (nowMs < inspectorThrottleWindowMs_ || (nowMs - inspectorThrottleWindowMs_) >= 250) {
        inspectorThrottleWindowMs_ = nowMs;
        inspectorThrottleCount_ = 0;
    }
    if (inspectorThrottleCount_ >= 30) {
        return;
    }

    if (inspectorLogPath_.empty()) {
        inspectorLogPath_ = ConfigManager::GetInspectorLogPath();
    }
    if (!inspectorDirCreated_) {
        std::error_code ec;
        std::filesystem::create_directories(std::filesystem::path(inspectorLogPath_).parent_path(), ec);
        inspectorDirCreated_ = true;
    }

    std::ofstream out{std::filesystem::path(inspectorLogPath_), std::ios::app | std::ios::binary};
    if (!out.is_open()) return;

    SYSTEMTIME st{};
    GetLocalTime(&st);
    for (const auto& entry : entries) {
        if (inspectorThrottleCount_ >= 30) break;
        ++inspectorThrottleCount_;
        out << std::setfill('0')
            << std::setw(2) << st.wHour << ":"
            << std::setw(2) << st.wMinute << ":"
            << std::setw(2) << st.wSecond << "."
            << std::setw(3) << st.wMilliseconds << " "
            << "VID=0x" << std::uppercase << std::hex << std::setw(4) << entry.vendorId << " "
            << "PID=0x" << std::setw(4) << entry.productId << " "
            << "UsagePage=0x" << std::setw(2) << entry.usagePage << " "
            << "Usage=0x" << std::setw(2) << entry.usage << " "
            << (entry.isButton ? "Button" : "Value") << "=" << std::dec << entry.value
            << "\n";
    }
}

} // namespace luma
