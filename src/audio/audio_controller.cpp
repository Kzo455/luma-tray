#include "audio/audio_controller.h"

#include <audioclient.h>

#include <algorithm>
#include <atomic>
#include <cmath>

namespace luma {

class AudioNotificationClient final : public IMMNotificationClient {
public:
    explicit AudioNotificationClient(HWND hwnd) noexcept : hwnd_(hwnd) {}

    void Deactivate() noexcept {
        active_.store(false, std::memory_order_release);
        hwnd_.store(nullptr, std::memory_order_release);
    }

    bool ConsumeDirty() noexcept {
        postPending_.store(false, std::memory_order_release);
        return dirty_.exchange(false, std::memory_order_acq_rel);
    }

    // IUnknown
    ULONG STDMETHODCALLTYPE AddRef() override {
        return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
    }

    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG next = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
        if (next == 0) {
            delete this;
        }
        return next;
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppvObject) override {
        if (!ppvObject) {
            return E_POINTER;
        }
        if (riid == __uuidof(IUnknown) || riid == __uuidof(IMMNotificationClient)) {
            *ppvObject = static_cast<IMMNotificationClient*>(this);
            AddRef();
            return S_OK;
        }
        *ppvObject = nullptr;
        return E_NOINTERFACE;
    }

    // IMMNotificationClient (invoked on MTA RPC thread)
    HRESULT STDMETHODCALLTYPE OnDeviceStateChanged(LPCWSTR, DWORD) override {
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnDeviceAdded(LPCWSTR) override {
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnDeviceRemoved(LPCWSTR) override {
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnDefaultDeviceChanged(EDataFlow flow, ERole role, LPCWSTR) override {
        if (flow == eRender && (role == eConsole || role == eMultimedia)) {
            if (active_.load(std::memory_order_acquire)) {
                dirty_.store(true, std::memory_order_release);
                HWND target = hwnd_.load(std::memory_order_acquire);
                if (target && !postPending_.exchange(true, std::memory_order_acq_rel)) {
                    if (!PostMessageW(target, WM_APP_AUDIO_ENDPOINT_CHANGED, 0, 0)) {
                        postPending_.store(false, std::memory_order_release);
                    }
                }
            }
        }
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnPropertyValueChanged(LPCWSTR, const PROPERTYKEY) override {
        return S_OK;
    }

private:
    ~AudioNotificationClient() = default;

    std::atomic<ULONG> refCount_{1};
    std::atomic<bool> active_{true};
    std::atomic<HWND> hwnd_{nullptr};
    std::atomic<bool> dirty_{false};
    std::atomic<bool> postPending_{false};
};

namespace {

bool IsEndpointTransientError(HRESULT hr) noexcept {
    return hr == AUDCLNT_E_DEVICE_INVALIDATED ||
           hr == AUDCLNT_E_SERVICE_NOT_RUNNING ||
           hr == HRESULT_FROM_WIN32(ERROR_NOT_FOUND) ||
           hr == CO_E_OBJNOTCONNECTED ||
           hr == RPC_E_DISCONNECTED;
}

} // namespace

AudioController::AudioController() noexcept = default;

AudioController::~AudioController() {
    Shutdown();
}

bool AudioController::Initialize(HWND notifyHwnd) {
    Shutdown();
    notifyHwnd_ = notifyHwnd;

    HRESULT hr = CoCreateInstance(
        __uuidof(MMDeviceEnumerator),
        nullptr,
        CLSCTX_ALL,
        __uuidof(IMMDeviceEnumerator),
        enumerator_.ReleaseAndVoidAddressOf());
    if (FAILED(hr) || !enumerator_) {
        enumerator_.Reset();
        return false;
    }

    notifyClient_.Attach(new AudioNotificationClient(notifyHwnd_));
    hr = enumerator_->RegisterEndpointNotificationCallback(notifyClient_.Get());
    if (FAILED(hr)) {
        notifyClient_->Deactivate();
        notifyClient_.Reset();
    }

    initialized_ = true;
    RebindEndpoint();
    return true;
}

void AudioController::Shutdown() noexcept {
    initialized_ = false;
    endpoint_.Reset();
    if (notifyClient_) {
        notifyClient_->Deactivate();
        if (enumerator_) {
            enumerator_->UnregisterEndpointNotificationCallback(notifyClient_.Get());
        }
        notifyClient_.Reset();
    }
    enumerator_.Reset();
    notifyHwnd_ = nullptr;
}

bool AudioController::RebindEndpoint() noexcept {
    endpoint_.Reset();
    if (notifyClient_) {
        notifyClient_->ConsumeDirty();
    }
    if (!enumerator_) {
        return false;
    }

    ComPtr<IMMDevice> device;
    HRESULT hr = enumerator_->GetDefaultAudioEndpoint(eRender, eConsole, device.ReleaseAndGetAddressOf());
    if (FAILED(hr) || !device) {
        return false;
    }

    hr = device->Activate(__uuidof(IAudioEndpointVolume), CLSCTX_ALL, nullptr, endpoint_.ReleaseAndVoidAddressOf());
    if (FAILED(hr)) {
        endpoint_.Reset();
        return false;
    }
    return true;
}

void AudioController::HandleEndpointChangedMessage() {
    if (!initialized_) {
        return;
    }
    RebindEndpoint();
}

AudioVolumeResult AudioController::GetVolumeState() {
    return AdjustVolumeByDelta(0, false);
}

AudioVolumeResult AudioController::AdjustVolumeByDelta(int deltaPercent, bool unmuteOnIncrease) {
    if (!initialized_) {
        return {};
    }

    if (!endpoint_ || (notifyClient_ && notifyClient_->ConsumeDirty())) {
        RebindEndpoint();
    }

    for (int attempt = 0; attempt < 2; ++attempt) {
        if (!endpoint_) {
            return {};
        }

        float scalar = 0.0f;
        HRESULT hr = endpoint_->GetMasterVolumeLevelScalar(&scalar);
        if (FAILED(hr)) {
            if (attempt == 0 && IsEndpointTransientError(hr) && RebindEndpoint()) {
                continue;
            }
            return {};
        }

        BOOL isMuted = FALSE;
        hr = endpoint_->GetMute(&isMuted);
        if (FAILED(hr)) {
            if (attempt == 0 && IsEndpointTransientError(hr) && RebindEndpoint()) {
                continue;
            }
            return {};
        }

        const int currentPct = std::clamp(static_cast<int>(std::lround(scalar * 100.0f)), 0, 100);
        const int newPct = std::clamp(currentPct + deltaPercent, 0, 100);

        if (deltaPercent > 0 && unmuteOnIncrease && isMuted) {
            hr = endpoint_->SetMute(FALSE, nullptr);
            if (FAILED(hr)) {
                if (attempt == 0 && IsEndpointTransientError(hr) && RebindEndpoint()) {
                    continue;
                }
                return {};
            }
            isMuted = FALSE;
        }

        if (deltaPercent != 0 && newPct != currentPct) {
            const float newScalar = static_cast<float>(newPct) / 100.0f;
            hr = endpoint_->SetMasterVolumeLevelScalar(newScalar, nullptr);
            if (FAILED(hr)) {
                if (attempt == 0 && IsEndpointTransientError(hr) && RebindEndpoint()) {
                    continue;
                }
                return {};
            }
        }

        return AudioVolumeResult{true, newPct, isMuted != FALSE};
    }

    return {};
}

} // namespace luma
