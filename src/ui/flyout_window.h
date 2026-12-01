#pragma once

#include "core/com_utils.h"
#include "core/types.h"

#include <d2d1.h>
#include <dwrite.h>

#include <functional>
#include <string>
#include <vector>

namespace luma {

class FlyoutWindow {
public:
    struct Callbacks {
        std::function<void(const std::wstring& monitorId, int brightness)> onSetMonitorBrightness;
        std::function<void()> onSyncAll;
        std::function<void()> onToggleSyncMode;
        std::function<void()> onRefreshMonitors;
    };

    FlyoutWindow() = default;
    ~FlyoutWindow();

    FlyoutWindow(const FlyoutWindow&) = delete;
    FlyoutWindow& operator=(const FlyoutWindow&) = delete;

    bool Initialize(HINSTANCE hInst,
                    Callbacks callbacks,
                    ID2D1Factory* d2dFactory = nullptr,
                    IDWriteFactory* dwriteFactory = nullptr);
    void Shutdown();

    void UpdateData(const std::vector<MonitorInfo>& monitors, const AppConfig& config);
    void ShowNearAnchor(const RECT* anchorRect);
    void Hide();
    bool IsVisible() const noexcept;
    bool WasRecentlyDismissed(uint64_t nowMs, uint64_t thresholdMs = 250) const noexcept;
    void OnThemeChanged();
    HWND Hwnd() const noexcept { return hwnd_; }
    UINT Dpi() const noexcept { return dpi_; }
    int DraggingSliderIndexForTest() const noexcept { return draggingSliderIdx_; }
    const std::wstring& DraggingMonitorIdForTest() const noexcept { return draggingMonitorId_; }

private:
    struct HitRect {
        D2D1_RECT_F rect{};
    };

    static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam);
    LRESULT HandleMessage(UINT msg, WPARAM wParam, LPARAM lParam);

    void ApplyDwmTheme();
    void EnsureDeviceResources();
    void DiscardDeviceResources();
    void Paint();
    void RecalcLayout(const RECT* anchorRect = nullptr, bool queryWindowDpi = true, bool forcePlacement = false);

    int HitTestSlider(float dipX, float dipY) const noexcept;
    int BrightnessFromSliderX(float dipX) const noexcept;
    static bool PtInRectF(const D2D1_RECT_F& r, float x, float y) noexcept;

    static constexpr float kWidthDip = 360.0f;
    static constexpr float kPaddingDip = 16.0f;
    static constexpr float kHeaderHeightDip = 52.0f;
    static constexpr float kRowHeightDip = 72.0f;
    static constexpr float kSliderLeftDip = 26.0f;
    static constexpr float kSliderRightDip = kWidthDip - 26.0f;

    HWND hwnd_ = nullptr;
    UINT dpi_ = 96;
    bool inRecalcLayout_ = false;
    bool backdropSupported_ = false;
    Callbacks callbacks_;

    std::vector<MonitorInfo> controllableMonitors_;
    AppConfig config_{};

    D2D1_RECT_F modeBtnRect_{};
    D2D1_RECT_F syncAllBtnRect_{};
    D2D1_RECT_F emptyRefreshBtnRect_{};
    std::vector<D2D1_RECT_F> sliderHitRects_;

    int draggingSliderIdx_ = -1;
    std::wstring draggingMonitorId_;
    int lastLayoutRowCount_ = -2;
    UINT lastLayoutDpi_ = 0;
    int hoveredSliderIdx_ = -1;
    int hoveredButton_ = 0; // 0=none, 1=mode, 2=syncAll, 3=refresh
    int lastWheelSliderIdx_ = -1;
    int wheelRemainder_ = 0;
    uint64_t lastDeactivatedMs_ = 0;

    ComPtr<ID2D1Factory> d2dFactory_;
    ComPtr<IDWriteFactory> dwriteFactory_;
    ComPtr<IDWriteTextFormat> titleFormat_;
    ComPtr<IDWriteTextFormat> labelFormat_;
    ComPtr<IDWriteTextFormat> smallFormat_;
    ComPtr<ID2D1HwndRenderTarget> renderTarget_;
};

} // namespace luma
