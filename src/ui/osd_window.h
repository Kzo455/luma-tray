#pragma once

#include "core/com_utils.h"
#include "core/types.h"

#include <d2d1.h>
#include <dwrite.h>

namespace luma {

enum class OsdMode : uint8_t {
    Brightness = 0,
    Volume
};

class OsdWindow {
public:
    OsdWindow() = default;
    ~OsdWindow();

    OsdWindow(const OsdWindow&) = delete;
    OsdWindow& operator=(const OsdWindow&) = delete;

    bool Initialize(HINSTANCE hInst, ID2D1Factory* d2dFactory = nullptr, IDWriteFactory* dwriteFactory = nullptr);
    void Shutdown();

    void ShowBrightness(int brightness);
    void ShowVolume(int volume, bool muted);
    void Hide();
    void OnThemeChanged();

private:
    static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam);
    LRESULT HandleMessage(UINT msg, WPARAM wParam, LPARAM lParam);

    void ApplyDwmTheme();
    void EnsureDeviceResources();
    void DiscardDeviceResources();
    void Paint();
    void UpdatePosition(bool queryWindowDpi = true);

    static constexpr UINT_PTR kHideTimerId = 3001;
    static constexpr UINT kHideDelayMs = 1500;
    static constexpr float kWidthDip = 224.0f;
    static constexpr float kHeightDip = 48.0f;

    HWND hwnd_ = nullptr;
    UINT dpi_ = 96;
    bool inUpdatePosition_ = false;
    bool backdropSupported_ = false;
    OsdMode mode_ = OsdMode::Brightness;
    int value_ = 50;
    bool muted_ = false;

    ComPtr<ID2D1Factory> d2dFactory_;
    ComPtr<IDWriteFactory> dwriteFactory_;
    ComPtr<IDWriteTextFormat> textFormat_;
    ComPtr<ID2D1HwndRenderTarget> renderTarget_;
};

} // namespace luma
