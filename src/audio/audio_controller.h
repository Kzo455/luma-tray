#pragma once

#include "core/com_utils.h"
#include "core/types.h"

#include <endpointvolume.h>
#include <mmdeviceapi.h>

namespace luma {

struct AudioVolumeResult {
    bool ok = false;
    int volumePercent = 0; // 0..100
    bool muted = false;
};

class AudioNotificationClient;

class AudioController {
public:
    AudioController() noexcept;
    ~AudioController();

    AudioController(const AudioController&) = delete;
    AudioController& operator=(const AudioController&) = delete;

    bool Initialize(HWND notifyHwnd);
    void Shutdown() noexcept;

    AudioVolumeResult GetVolumeState();
    AudioVolumeResult AdjustVolumeByDelta(int deltaPercent, bool unmuteOnIncrease = true);
    void HandleEndpointChangedMessage();

    bool IsInitialized() const noexcept { return initialized_; }
    bool HasEndpoint() const noexcept { return static_cast<bool>(endpoint_); }

private:
    bool RebindEndpoint() noexcept;

    HWND notifyHwnd_ = nullptr;
    bool initialized_ = false;
    ComPtr<IMMDeviceEnumerator> enumerator_;
    ComPtr<IAudioEndpointVolume> endpoint_;
    ComPtr<AudioNotificationClient> notifyClient_;
};

} // namespace luma
