#include "ui/flyout_window.h"

#include "ui/theme_utils.h"

#include <dwmapi.h>
#include <windowsx.h>

#include <algorithm>
#include <cmath>

namespace luma {
namespace {

constexpr const wchar_t* kFlyoutClassName = L"LumaTray_FlyoutWindow";

D2D1_COLOR_F ColorFromRef(COLORREF c, float alpha = 1.0f) noexcept {
    return D2D1::ColorF(
        static_cast<float>(GetRValue(c)) / 255.0f,
        static_cast<float>(GetGValue(c)) / 255.0f,
        static_cast<float>(GetBValue(c)) / 255.0f,
        alpha);
}

} // namespace

FlyoutWindow::~FlyoutWindow() {
    Shutdown();
}

bool FlyoutWindow::Initialize(HINSTANCE hInst,
                              Callbacks callbacks,
                              ID2D1Factory* d2dFactory,
                              IDWriteFactory* dwriteFactory) {
    callbacks_ = std::move(callbacks);

    if (d2dFactory) {
        d2dFactory_ = ComPtr<ID2D1Factory>(d2dFactory);
    } else {
        const HRESULT hr = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, d2dFactory_.ReleaseAndGetAddressOf());
        if (FAILED(hr)) return false;
    }

    if (dwriteFactory) {
        dwriteFactory_ = ComPtr<IDWriteFactory>(dwriteFactory);
    } else {
        const HRESULT hr = DWriteCreateFactory(
            DWRITE_FACTORY_TYPE_SHARED,
            __uuidof(IDWriteFactory),
            reinterpret_cast<IUnknown**>(dwriteFactory_.ReleaseAndGetAddressOf()));
        if (FAILED(hr)) return false;
    }

    const wchar_t* fontName = L"Segoe UI Variable Text";
    dwriteFactory_->CreateTextFormat(fontName, nullptr, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL,
                                     DWRITE_FONT_STRETCH_NORMAL, 15.0f, L"", titleFormat_.ReleaseAndGetAddressOf());
    if (!titleFormat_) {
        fontName = L"Segoe UI";
        dwriteFactory_->CreateTextFormat(fontName, nullptr, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL,
                                         DWRITE_FONT_STRETCH_NORMAL, 15.0f, L"", titleFormat_.ReleaseAndGetAddressOf());
    }
    if (titleFormat_) {
        titleFormat_->SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }

    dwriteFactory_->CreateTextFormat(fontName, nullptr, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_STYLE_NORMAL,
                                     DWRITE_FONT_STRETCH_NORMAL, 13.0f, L"", labelFormat_.ReleaseAndGetAddressOf());
    if (labelFormat_) {
        labelFormat_->SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        labelFormat_->SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        ComPtr<IDWriteInlineObject> ellipsis;
        if (SUCCEEDED(dwriteFactory_->CreateEllipsisTrimmingSign(labelFormat_.Get(), ellipsis.ReleaseAndGetAddressOf()))) {
            DWRITE_TRIMMING trim{DWRITE_TRIMMING_GRANULARITY_CHARACTER, 0, 0};
            labelFormat_->SetTrimming(&trim, ellipsis.Get());
        }
    }

    dwriteFactory_->CreateTextFormat(fontName, nullptr, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                                     DWRITE_FONT_STRETCH_NORMAL, 11.5f, L"", smallFormat_.ReleaseAndGetAddressOf());
    if (smallFormat_) {
        smallFormat_->SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        smallFormat_->SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    }

    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.style = CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = FlyoutWindow::WndProc;
    wc.hInstance = hInst;
    wc.lpszClassName = kFlyoutClassName;
    wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    RegisterClassExW(&wc);

    hwnd_ = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        kFlyoutClassName,
        L"LumaTray",
        WS_POPUP,
        0, 0, 360, 160,
        nullptr,
        nullptr,
        hInst,
        this);
    if (!hwnd_) return false;

    dpi_ = GetDpiForWindow(hwnd_);
    if (dpi_ == 0) dpi_ = 96;

    ApplyDwmTheme();
    return true;
}

void FlyoutWindow::Shutdown() {
    DiscardDeviceResources();
    if (hwnd_) {
        DestroyWindow(hwnd_);
        hwnd_ = nullptr;
    }
    draggingSliderIdx_ = -1;
    draggingMonitorId_.clear();
    hoveredSliderIdx_ = -1;
    hoveredButton_ = 0;
    callbacks_ = {};
    smallFormat_.Reset();
    labelFormat_.Reset();
    titleFormat_.Reset();
    dwriteFactory_.Reset();
    d2dFactory_.Reset();
}

void FlyoutWindow::ApplyDwmTheme() {
    if (!hwnd_) return;
    const BOOL isDark = AppsUseLightTheme() ? FALSE : TRUE;
    DwmSetWindowAttribute(hwnd_, DWMWA_USE_IMMERSIVE_DARK_MODE, &isDark, sizeof(isDark));

    const DWM_WINDOW_CORNER_PREFERENCE corner = DWMWCP_ROUND;
    DwmSetWindowAttribute(hwnd_, DWMWA_WINDOW_CORNER_PREFERENCE, &corner, sizeof(corner));

    const int backdrop = DWMSBT_TRANSIENTWINDOW;
    backdropSupported_ = SUCCEEDED(DwmSetWindowAttribute(hwnd_, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop, sizeof(backdrop)));

    const MARGINS margins{-1, -1, -1, -1};
    DwmExtendFrameIntoClientArea(hwnd_, &margins);
}

void FlyoutWindow::OnThemeChanged() {
    ApplyDwmTheme();
    if (hwnd_ && IsWindowVisible(hwnd_)) {
        InvalidateRect(hwnd_, nullptr, FALSE);
    }
}

void FlyoutWindow::UpdateData(const std::vector<MonitorInfo>& monitors, const AppConfig& config) {
    config_ = config;
    controllableMonitors_.clear();
    for (const auto& m : monitors) {
        if (m.supportsBrightness) {
            controllableMonitors_.push_back(m);
        }
    }
    if (draggingSliderIdx_ >= 0 || !draggingMonitorId_.empty()) {
        int matchedIdx = -1;
        if (!draggingMonitorId_.empty()) {
            for (size_t i = 0; i < controllableMonitors_.size(); ++i) {
                if (controllableMonitors_[i].id == draggingMonitorId_) {
                    matchedIdx = static_cast<int>(i);
                    break;
                }
            }
        }
        if (matchedIdx >= 0) {
            draggingSliderIdx_ = matchedIdx;
        } else {
            draggingSliderIdx_ = -1;
            draggingMonitorId_.clear();
            if (hwnd_ && GetCapture() == hwnd_) {
                ReleaseCapture();
            }
        }
    }
    if (hoveredSliderIdx_ >= static_cast<int>(controllableMonitors_.size())) {
        hoveredSliderIdx_ = -1;
    }
    RecalcLayout(nullptr);
    if (hwnd_ && IsWindowVisible(hwnd_)) {
        InvalidateRect(hwnd_, nullptr, FALSE);
    }
}

void FlyoutWindow::ShowNearAnchor(const RECT* anchorRect) {
    if (!hwnd_) return;
    RecalcLayout(anchorRect, true, true);
    ShowWindow(hwnd_, SW_SHOW);
    SetForegroundWindow(hwnd_);
    InvalidateRect(hwnd_, nullptr, FALSE);
}

void FlyoutWindow::Hide() {
    if (!hwnd_) return;
    if (draggingSliderIdx_ >= 0 || !draggingMonitorId_.empty()) {
        draggingSliderIdx_ = -1;
        draggingMonitorId_.clear();
        if (GetCapture() == hwnd_) {
            ReleaseCapture();
        }
    }
    lastWheelSliderIdx_ = -1;
    wheelRemainder_ = 0;
    ShowWindow(hwnd_, SW_HIDE);
}

bool FlyoutWindow::IsVisible() const noexcept {
    return hwnd_ != nullptr && IsWindowVisible(hwnd_) != FALSE;
}

bool FlyoutWindow::WasRecentlyDismissed(uint64_t nowMs, uint64_t thresholdMs) const noexcept {
    return lastDeactivatedMs_ > 0 && nowMs >= lastDeactivatedMs_ && (nowMs - lastDeactivatedMs_) <= thresholdMs;
}

void FlyoutWindow::RecalcLayout(const RECT* anchorRect, bool queryWindowDpi, bool forcePlacement) {
    if (!hwnd_) return;

    struct ReentrancyGuard {
        bool& flag;
        explicit ReentrancyGuard(bool& f) noexcept : flag(f) { flag = true; }
        ~ReentrancyGuard() { flag = false; }
    };
    ReentrancyGuard guard(inRecalcLayout_);

    const float totalHeightDip = controllableMonitors_.empty()
        ? (kHeaderHeightDip + 104.0f)
        : (kHeaderHeightDip + static_cast<float>(controllableMonitors_.size()) * kRowHeightDip + 12.0f);

    modeBtnRect_ = D2D1::RectF(kWidthDip - 156.0f, 13.0f, kWidthDip - 88.0f, 39.0f);
    syncAllBtnRect_ = D2D1::RectF(kWidthDip - 80.0f, 13.0f, kWidthDip - 16.0f, 39.0f);

    emptyRefreshBtnRect_ = D2D1::RectF(20.0f, kHeaderHeightDip + 50.0f, 118.0f, kHeaderHeightDip + 80.0f);

    sliderHitRects_.resize(controllableMonitors_.size());
    for (size_t i = 0; i < controllableMonitors_.size(); ++i) {
        const float rowTop = kHeaderHeightDip + static_cast<float>(i) * kRowHeightDip;
        sliderHitRects_[i] = D2D1::RectF(kSliderLeftDip - 8.0f, rowTop + 34.0f, kSliderRightDip + 8.0f, rowTop + 62.0f);
    }

    if (queryWindowDpi) {
        const UINT queriedDpi = GetDpiForWindow(hwnd_);
        if (queriedDpi != 0) {
            dpi_ = queriedDpi;
        }
    }
    if (dpi_ == 0) {
        dpi_ = 96;
    }

    const int currentRowCount = controllableMonitors_.empty()
        ? -1
        : static_cast<int>(controllableMonitors_.size());
    const bool layoutChanged =
        forcePlacement ||
        (anchorRect != nullptr) ||
        (currentRowCount != lastLayoutRowCount_) ||
        (dpi_ != lastLayoutDpi_);
    if (!layoutChanged) {
        return;
    }

    int wPx = 0;
    int hPx = 0;

    auto applyWindowPlacement = [&](UINT targetDpi) {
        const float scale = static_cast<float>(targetDpi) / 96.0f;
        wPx = static_cast<int>(std::lround(kWidthDip * scale));
        hPx = static_cast<int>(std::lround(totalHeightDip * scale));

        RECT curRect{};
        GetWindowRect(hwnd_, &curRect);

        if (anchorRect || !IsWindowVisible(hwnd_)) {
            POINT pt{};
            if (anchorRect) {
                pt.x = (anchorRect->left + anchorRect->right) / 2;
                pt.y = (anchorRect->top + anchorRect->bottom) / 2;
            } else {
                GetCursorPos(&pt);
            }

            HMONITOR hMon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            MONITORINFO mi{};
            mi.cbSize = sizeof(mi);
            GetMonitorInfoW(hMon, &mi);

            const int gap = static_cast<int>(std::lround(12.0f * scale));
            int x = 0;
            int y = 0;
            if (anchorRect) {
                x = anchorRect->right - wPx;
                y = anchorRect->top - hPx - gap;
                if (y < mi.rcWork.top) {
                    y = anchorRect->bottom + gap;
                }
            } else {
                x = mi.rcWork.right - wPx - gap;
                y = mi.rcWork.bottom - hPx - gap;
            }

            const int minX = static_cast<int>(mi.rcWork.left + gap);
            const int maxX = std::max(minX, static_cast<int>(mi.rcWork.right - wPx - gap));
            const int minY = static_cast<int>(mi.rcWork.top + gap);
            const int maxY = std::max(minY, static_cast<int>(mi.rcWork.bottom - hPx - gap));
            x = std::clamp(x, minX, maxX);
            y = std::clamp(y, minY, maxY);

            SetWindowPos(hwnd_, HWND_TOPMOST, x, y, wPx, hPx, SWP_NOACTIVATE);
        } else {
            // Adjust height while keeping bottom anchored above taskbar on the current monitor
            HMONITOR hMon = MonitorFromWindow(hwnd_, MONITOR_DEFAULTTONEAREST);
            MONITORINFO mi{};
            mi.cbSize = sizeof(mi);
            GetMonitorInfoW(hMon, &mi);

            const int gap = static_cast<int>(std::lround(12.0f * scale));
            const int minX = static_cast<int>(mi.rcWork.left + gap);
            const int maxX = std::max(minX, static_cast<int>(mi.rcWork.right - wPx - gap));
            const int minY = static_cast<int>(mi.rcWork.top + gap);
            const int maxY = std::max(minY, static_cast<int>(mi.rcWork.bottom - hPx - gap));
            const int newX = std::clamp(static_cast<int>(curRect.left), minX, maxX);
            const int newY = std::clamp(static_cast<int>(curRect.bottom - hPx), minY, maxY);
            SetWindowPos(hwnd_, HWND_TOPMOST, newX, newY, wPx, hPx, SWP_NOACTIVATE);
        }
    };

    const UINT initialDpi = dpi_;
    applyWindowPlacement(initialDpi);

    // Moving to a monitor with a different DPI fires WM_DPICHANGED synchronously inside SetWindowPos.
    // Re-apply placement and size using the new monitor's DPI and the original anchorRect.
    if (queryWindowDpi) {
        const UINT postDpi = GetDpiForWindow(hwnd_);
        if (postDpi != 0) {
            dpi_ = postDpi;
        }
        if (dpi_ != initialDpi) {
            applyWindowPlacement(dpi_);
        }
    }

    lastLayoutRowCount_ = currentRowCount;
    lastLayoutDpi_ = dpi_;

    if (renderTarget_) {
        renderTarget_->Resize(D2D1::SizeU(static_cast<UINT32>(wPx), static_cast<UINT32>(hPx)));
        renderTarget_->SetDpi(static_cast<float>(dpi_), static_cast<float>(dpi_));
    }
}

void FlyoutWindow::EnsureDeviceResources() {
    if (renderTarget_ || !hwnd_ || !d2dFactory_) return;

    RECT rc{};
    GetClientRect(hwnd_, &rc);
    const D2D1_SIZE_U size = D2D1::SizeU(
        static_cast<UINT32>(std::max<LONG>(1, rc.right - rc.left)),
        static_cast<UINT32>(std::max<LONG>(1, rc.bottom - rc.top)));

    const D2D1_RENDER_TARGET_PROPERTIES rtProps = D2D1::RenderTargetProperties(
        D2D1_RENDER_TARGET_TYPE_DEFAULT,
        D2D1::PixelFormat(DXGI_FORMAT_UNKNOWN, D2D1_ALPHA_MODE_PREMULTIPLIED),
        static_cast<float>(dpi_),
        static_cast<float>(dpi_));

    d2dFactory_->CreateHwndRenderTarget(
        rtProps,
        D2D1::HwndRenderTargetProperties(hwnd_, size),
        renderTarget_.ReleaseAndGetAddressOf());
}

void FlyoutWindow::DiscardDeviceResources() {
    renderTarget_.Reset();
}

void FlyoutWindow::Paint() {
    EnsureDeviceResources();
    if (!renderTarget_) return;

    RECT rc{};
    GetClientRect(hwnd_, &rc);
    const float scale = static_cast<float>(dpi_) / 96.0f;
    const float widthDip = static_cast<float>(rc.right - rc.left) / scale;
    const float heightDip = static_cast<float>(rc.bottom - rc.top) / scale;

    const bool light = AppsUseLightTheme();
    // With DWMSBT_TRANSIENTWINDOW + DwmExtendFrameIntoClientArea(-1), clearing with transparent black
    // lets DWM Acrylic render cleanly; fallback uses valid premultiplied alpha when DWM backdrop is unavailable.
    const D2D1_COLOR_F bgTint = backdropSupported_
        ? D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.0f)
        : (light
            ? D2D1::ColorF(0.95f * 0.95f, 0.95f * 0.95f, 0.96f * 0.95f, 0.95f)
            : D2D1::ColorF(0.13f * 0.95f, 0.13f * 0.95f, 0.14f * 0.95f, 0.95f));
    const D2D1_COLOR_F cardBg = light
        ? D2D1::ColorF(1.0f, 1.0f, 1.0f, 0.55f)
        : D2D1::ColorF(1.0f, 1.0f, 1.0f, 0.06f);
    const D2D1_COLOR_F btnBg = light
        ? D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.06f)
        : D2D1::ColorF(1.0f, 1.0f, 1.0f, 0.09f);
    const D2D1_COLOR_F btnHoverBg = light
        ? D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.12f)
        : D2D1::ColorF(1.0f, 1.0f, 1.0f, 0.15f);
    const D2D1_COLOR_F borderCol = light
        ? D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.09f)
        : D2D1::ColorF(1.0f, 1.0f, 1.0f, 0.11f);
    const D2D1_COLOR_F fgCol = light
        ? D2D1::ColorF(0.10f, 0.10f, 0.10f, 1.0f)
        : D2D1::ColorF(0.96f, 0.96f, 0.96f, 1.0f);
    const D2D1_COLOR_F subFgCol = light
        ? D2D1::ColorF(0.35f, 0.35f, 0.38f, 1.0f)
        : D2D1::ColorF(0.72f, 0.72f, 0.76f, 1.0f);
    const D2D1_COLOR_F trackCol = light
        ? D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.16f)
        : D2D1::ColorF(1.0f, 1.0f, 1.0f, 0.20f);
    const D2D1_COLOR_F accentCol = ColorFromRef(GetWindowsAccentColor(), 1.0f);

    renderTarget_->BeginDraw();
    renderTarget_->Clear(bgTint);

    ComPtr<ID2D1SolidColorBrush> brush;
    renderTarget_->CreateSolidColorBrush(fgCol, brush.ReleaseAndGetAddressOf());
    if (!brush) {
        if (renderTarget_->EndDraw() == D2DERR_RECREATE_TARGET) {
            DiscardDeviceResources();
        }
        return;
    }

    // Outer subtle border
    brush->SetColor(borderCol);
    renderTarget_->DrawRoundedRectangle(
        D2D1::RoundedRect(D2D1::RectF(0.5f, 0.5f, widthDip - 0.5f, heightDip - 0.5f), 8.0f, 8.0f),
        brush.Get(), 1.0f);

    // Header title
    if (titleFormat_) {
        brush->SetColor(fgCol);
        const std::wstring title = L"LumaTray";
        renderTarget_->DrawTextW(title.c_str(), static_cast<UINT32>(title.size()), titleFormat_.Get(),
                                 D2D1::RectF(18.0f, 8.0f, 180.0f, 44.0f), brush.Get());
    }

    // Mode toggle pill button
    brush->SetColor(hoveredButton_ == 1 ? btnHoverBg : btnBg);
    renderTarget_->FillRoundedRectangle(D2D1::RoundedRect(modeBtnRect_, 5.0f, 5.0f), brush.Get());
    if (smallFormat_) {
        brush->SetColor(fgCol);
        const std::wstring modeStr = (config_.syncMode == SyncMode::Absolute) ? L"Absolute" : L"Relative";
        renderTarget_->DrawTextW(modeStr.c_str(), static_cast<UINT32>(modeStr.size()), smallFormat_.Get(),
                                 modeBtnRect_, brush.Get());
    }

    // Sync All button
    brush->SetColor(hoveredButton_ == 2 ? btnHoverBg : btnBg);
    renderTarget_->FillRoundedRectangle(D2D1::RoundedRect(syncAllBtnRect_, 5.0f, 5.0f), brush.Get());
    if (smallFormat_) {
        brush->SetColor(fgCol);
        const std::wstring syncStr = L"Sync All";
        renderTarget_->DrawTextW(syncStr.c_str(), static_cast<UINT32>(syncStr.size()), smallFormat_.Get(),
                                 syncAllBtnRect_, brush.Get());
    }

    // Divider line under header
    brush->SetColor(borderCol);
    renderTarget_->DrawLine(D2D1::Point2F(16.0f, kHeaderHeightDip - 1.0f),
                            D2D1::Point2F(widthDip - 16.0f, kHeaderHeightDip - 1.0f), brush.Get(), 1.0f);

    if (controllableMonitors_.empty()) {
        if (labelFormat_) {
            brush->SetColor(subFgCol);
            labelFormat_->SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            const std::wstring msg = L"No WMI, DDC/CI, or HDR monitors detected.";
            renderTarget_->DrawTextW(msg.c_str(), static_cast<UINT32>(msg.size()), labelFormat_.Get(),
                                     D2D1::RectF(20.0f, kHeaderHeightDip + 12.0f, widthDip - 20.0f, kHeaderHeightDip + 40.0f),
                                     brush.Get());
        }

        brush->SetColor(hoveredButton_ == 3 ? btnHoverBg : btnBg);
        renderTarget_->FillRoundedRectangle(D2D1::RoundedRect(emptyRefreshBtnRect_, 5.0f, 5.0f), brush.Get());
        if (smallFormat_) {
            brush->SetColor(fgCol);
            const std::wstring refStr = L"Refresh";
            renderTarget_->DrawTextW(refStr.c_str(), static_cast<UINT32>(refStr.size()), smallFormat_.Get(),
                                     emptyRefreshBtnRect_, brush.Get());
        }
    } else {
        for (size_t i = 0; i < controllableMonitors_.size(); ++i) {
            const auto& m = controllableMonitors_[i];
            const float rowTop = kHeaderHeightDip + static_cast<float>(i) * kRowHeightDip + 6.0f;
            const D2D1_RECT_F cardRect = D2D1::RectF(14.0f, rowTop, widthDip - 14.0f, rowTop + kRowHeightDip - 8.0f);

            brush->SetColor(cardBg);
            renderTarget_->FillRoundedRectangle(D2D1::RoundedRect(cardRect, 6.0f, 6.0f), brush.Get());

            // Monitor label + backend badge + percentage
            if (labelFormat_) {
                brush->SetColor(fgCol);
                labelFormat_->SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                renderTarget_->DrawTextW(
                    m.name.c_str(),
                    static_cast<UINT32>(m.name.size()),
                    labelFormat_.Get(),
                    D2D1::RectF(kSliderLeftDip, rowTop + 6.0f, widthDip - 122.0f, rowTop + 28.0f),
                    brush.Get());

                // Percentage on right
                const std::wstring pctStr = std::to_wstring(m.brightness) + L"%";
                labelFormat_->SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                renderTarget_->DrawTextW(
                    pctStr.c_str(),
                    static_cast<UINT32>(pctStr.size()),
                    labelFormat_.Get(),
                    D2D1::RectF(widthDip - 72.0f, rowTop + 6.0f, kSliderRightDip, rowTop + 28.0f),
                    brush.Get());
            }

            // Backend badge
            const D2D1_RECT_F badgeRect = D2D1::RectF(widthDip - 118.0f, rowTop + 9.0f, widthDip - 72.0f, rowTop + 25.0f);
            brush->SetColor(btnBg);
            renderTarget_->FillRoundedRectangle(D2D1::RoundedRect(badgeRect, 3.0f, 3.0f), brush.Get());
            if (smallFormat_) {
                brush->SetColor(subFgCol);
                const std::wstring bName = BackendTypeName(m.backend);
                renderTarget_->DrawTextW(bName.c_str(), static_cast<UINT32>(bName.size()), smallFormat_.Get(),
                                         badgeRect, brush.Get());
            }

            // Slider track
            const float trackCy = rowTop + 44.0f;
            const float trackHalfH = 2.5f;
            const float pctNorm = static_cast<float>(ClampBrightness(m.brightness, 0, 100)) / 100.0f;
            const float thumbX = kSliderLeftDip + (kSliderRightDip - kSliderLeftDip) * pctNorm;

            brush->SetColor(trackCol);
            renderTarget_->FillRoundedRectangle(
                D2D1::RoundedRect(D2D1::RectF(kSliderLeftDip, trackCy - trackHalfH, kSliderRightDip, trackCy + trackHalfH),
                                  trackHalfH, trackHalfH),
                brush.Get());

            if (thumbX > kSliderLeftDip) {
                brush->SetColor(accentCol);
                renderTarget_->FillRoundedRectangle(
                    D2D1::RoundedRect(D2D1::RectF(kSliderLeftDip, trackCy - trackHalfH, thumbX, trackCy + trackHalfH),
                                      trackHalfH, trackHalfH),
                    brush.Get());
            }

            // Thumb
            const bool active = (draggingSliderIdx_ == static_cast<int>(i) || hoveredSliderIdx_ == static_cast<int>(i));
            const float outerR = active ? 9.0f : 8.0f;
            const float innerR = (draggingSliderIdx_ == static_cast<int>(i)) ? 3.5f : (active ? 5.5f : 4.5f);

            brush->SetColor(light ? D2D1::ColorF(1.0f, 1.0f, 1.0f, 1.0f) : D2D1::ColorF(0.28f, 0.28f, 0.30f, 1.0f));
            renderTarget_->FillEllipse(D2D1::Ellipse(D2D1::Point2F(thumbX, trackCy), outerR, outerR), brush.Get());

            brush->SetColor(borderCol);
            renderTarget_->DrawEllipse(D2D1::Ellipse(D2D1::Point2F(thumbX, trackCy), outerR, outerR), brush.Get(), 1.0f);

            brush->SetColor(accentCol);
            renderTarget_->FillEllipse(D2D1::Ellipse(D2D1::Point2F(thumbX, trackCy), innerR, innerR), brush.Get());
        }
    }

    const HRESULT hr = renderTarget_->EndDraw();
    if (hr == D2DERR_RECREATE_TARGET) {
        DiscardDeviceResources();
    }
}

bool FlyoutWindow::PtInRectF(const D2D1_RECT_F& r, float x, float y) noexcept {
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
}

int FlyoutWindow::HitTestSlider(float dipX, float dipY) const noexcept {
    for (size_t i = 0; i < sliderHitRects_.size(); ++i) {
        if (PtInRectF(sliderHitRects_[i], dipX, dipY)) {
            return static_cast<int>(i);
        }
    }
    return -1;
}

int FlyoutWindow::BrightnessFromSliderX(float dipX) const noexcept {
    const float norm = std::clamp((dipX - kSliderLeftDip) / (kSliderRightDip - kSliderLeftDip), 0.0f, 1.0f);
    return ClampBrightness(static_cast<int>(std::lround(norm * 100.0f)), 0, 100);
}

LRESULT CALLBACK FlyoutWindow::WndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    FlyoutWindow* self = nullptr;
    if (msg == WM_NCCREATE) {
        const auto* cs = reinterpret_cast<const CREATESTRUCTW*>(lParam);
        self = reinterpret_cast<FlyoutWindow*>(cs->lpCreateParams);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
        self->hwnd_ = hwnd;
    } else {
        self = reinterpret_cast<FlyoutWindow*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    }

    if (self) {
        return self->HandleMessage(msg, wParam, lParam);
    }
    return DefWindowProcW(hwnd, msg, wParam, lParam);
}

LRESULT FlyoutWindow::HandleMessage(UINT msg, WPARAM wParam, LPARAM lParam) {
    const float scale = static_cast<float>(dpi_ > 0 ? dpi_ : 96) / 96.0f;

    switch (msg) {
        case WM_PAINT: {
            PAINTSTRUCT ps{};
            BeginPaint(hwnd_, &ps);
            Paint();
            EndPaint(hwnd_, &ps);
            return 0;
        }
        case WM_ERASEBKGND:
            return 1;

        case WM_ACTIVATE:
            if (LOWORD(wParam) == WA_INACTIVE) {
                lastDeactivatedMs_ = GetTickCount64();
                Hide();
            }
            return 0;

        case WM_KEYDOWN:
            if (wParam == VK_ESCAPE) {
                Hide();
                return 0;
            }
            break;

        case WM_LBUTTONDOWN: {
            const float dipX = static_cast<float>(GET_X_LPARAM(lParam)) / scale;
            const float dipY = static_cast<float>(GET_Y_LPARAM(lParam)) / scale;

            if (PtInRectF(modeBtnRect_, dipX, dipY)) {
                if (callbacks_.onToggleSyncMode) callbacks_.onToggleSyncMode();
                return 0;
            }
            if (PtInRectF(syncAllBtnRect_, dipX, dipY)) {
                if (callbacks_.onSyncAll) callbacks_.onSyncAll();
                return 0;
            }
            if (controllableMonitors_.empty()) {
                if (PtInRectF(emptyRefreshBtnRect_, dipX, dipY)) {
                    if (callbacks_.onRefreshMonitors) callbacks_.onRefreshMonitors();
                    return 0;
                }
            }

            const int idx = HitTestSlider(dipX, dipY);
            if (idx >= 0 && idx < static_cast<int>(controllableMonitors_.size())) {
                draggingSliderIdx_ = idx;
                draggingMonitorId_ = controllableMonitors_[idx].id;
                SetCapture(hwnd_);
                const int val = BrightnessFromSliderX(dipX);
                if (callbacks_.onSetMonitorBrightness) {
                    callbacks_.onSetMonitorBrightness(controllableMonitors_[idx].id, val);
                }
                InvalidateRect(hwnd_, nullptr, FALSE);
            }
            return 0;
        }

        case WM_MOUSEMOVE: {
            const float dipX = static_cast<float>(GET_X_LPARAM(lParam)) / scale;
            const float dipY = static_cast<float>(GET_Y_LPARAM(lParam)) / scale;

            if (draggingSliderIdx_ >= 0 && draggingSliderIdx_ < static_cast<int>(controllableMonitors_.size())) {
                const int val = BrightnessFromSliderX(dipX);
                if (callbacks_.onSetMonitorBrightness) {
                    callbacks_.onSetMonitorBrightness(controllableMonitors_[draggingSliderIdx_].id, val);
                }
                InvalidateRect(hwnd_, nullptr, FALSE);
                return 0;
            }

            int newHoverBtn = 0;
            if (PtInRectF(modeBtnRect_, dipX, dipY)) newHoverBtn = 1;
            else if (PtInRectF(syncAllBtnRect_, dipX, dipY)) newHoverBtn = 2;
            else if (controllableMonitors_.empty() && PtInRectF(emptyRefreshBtnRect_, dipX, dipY)) newHoverBtn = 3;

            const int newHoverSlider = HitTestSlider(dipX, dipY);
            if (newHoverBtn != hoveredButton_ || newHoverSlider != hoveredSliderIdx_) {
                hoveredButton_ = newHoverBtn;
                hoveredSliderIdx_ = newHoverSlider;
                TRACKMOUSEEVENT tme{sizeof(tme), TME_LEAVE, hwnd_, 0};
                TrackMouseEvent(&tme);
                InvalidateRect(hwnd_, nullptr, FALSE);
            }
            return 0;
        }

        case WM_MOUSELEAVE:
            hoveredButton_ = 0;
            hoveredSliderIdx_ = -1;
            InvalidateRect(hwnd_, nullptr, FALSE);
            return 0;

        case WM_LBUTTONUP:
            if (draggingSliderIdx_ >= 0 || !draggingMonitorId_.empty()) {
                draggingSliderIdx_ = -1;
                draggingMonitorId_.clear();
                if (GetCapture() == hwnd_) {
                    ReleaseCapture();
                }
                InvalidateRect(hwnd_, nullptr, FALSE);
            }
            return 0;

        case WM_CAPTURECHANGED:
            if (reinterpret_cast<HWND>(lParam) != hwnd_ &&
                (draggingSliderIdx_ >= 0 || !draggingMonitorId_.empty())) {
                draggingSliderIdx_ = -1;
                draggingMonitorId_.clear();
                InvalidateRect(hwnd_, nullptr, FALSE);
            }
            return 0;

        case WM_MOUSEWHEEL: {
            POINT pt{GET_X_LPARAM(lParam), GET_Y_LPARAM(lParam)};
            ScreenToClient(hwnd_, &pt);
            const float dipX = static_cast<float>(pt.x) / scale;
            const float dipY = static_cast<float>(pt.y) / scale;
            int idx = HitTestSlider(dipX, dipY);
            if (idx < 0 && !controllableMonitors_.empty()) {
                // Also allow scrolling over the whole monitor card row
                const int row = static_cast<int>((dipY - kHeaderHeightDip) / kRowHeightDip);
                if (row >= 0 && row < static_cast<int>(controllableMonitors_.size())) {
                    idx = row;
                }
            }
            if (idx >= 0 && idx < static_cast<int>(controllableMonitors_.size())) {
                if (idx != lastWheelSliderIdx_) {
                    wheelRemainder_ = 0;
                    lastWheelSliderIdx_ = idx;
                }
                const int wheelDelta = GET_WHEEL_DELTA_WPARAM(wParam);
                if (wheelDelta != 0) {
                    if ((wheelDelta > 0 && wheelRemainder_ < 0) || (wheelDelta < 0 && wheelRemainder_ > 0)) {
                        wheelRemainder_ = 0;
                    }
                    wheelRemainder_ += wheelDelta;
                    const int notches = wheelRemainder_ / WHEEL_DELTA;
                    wheelRemainder_ %= WHEEL_DELTA;
                    const int stepPerNotch = std::clamp(config_.mouseBrightnessStep, 1, 50);
                    const int delta = notches * stepPerNotch;
                    if (delta != 0) {
                        const int next = ClampBrightness(controllableMonitors_[idx].brightness + delta, 0, 100);
                        if (callbacks_.onSetMonitorBrightness) {
                            callbacks_.onSetMonitorBrightness(controllableMonitors_[idx].id, next);
                        }
                    }
                }
            }
            return 0;
        }

        case WM_DPICHANGED: {
            const UINT newDpi = HIWORD(wParam);
            if (newDpi != 0) {
                dpi_ = newDpi;
            }
            if (!inRecalcLayout_) {
                RecalcLayout(nullptr, false);
            }
            return 0;
        }

        case WM_CLOSE:
            Hide();
            return 0;

        case WM_NCDESTROY:
            SetWindowLongPtrW(hwnd_, GWLP_USERDATA, 0);
            hwnd_ = nullptr;
            return 0;

        default:
            break;
    }
    return DefWindowProcW(hwnd_, msg, wParam, lParam);
}

} // namespace luma
