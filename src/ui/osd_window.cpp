#include "ui/osd_window.h"

#include "ui/theme_utils.h"

#include <dwmapi.h>

#include <algorithm>
#include <cmath>
#include <iterator>
#include <string>

namespace luma {
namespace {

constexpr const wchar_t* kOsdClassName = L"LumaTray_OsdWindow";

D2D1_COLOR_F ColorFromRef(COLORREF c, float alpha = 1.0f) noexcept {
    return D2D1::ColorF(
        static_cast<float>(GetRValue(c)) / 255.0f,
        static_cast<float>(GetGValue(c)) / 255.0f,
        static_cast<float>(GetBValue(c)) / 255.0f,
        alpha);
}

} // namespace

OsdWindow::~OsdWindow() {
    Shutdown();
}

bool OsdWindow::Initialize(HINSTANCE hInst, ID2D1Factory* d2dFactory, IDWriteFactory* dwriteFactory) {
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

    dwriteFactory_->CreateTextFormat(
        L"Segoe UI Variable Text",
        nullptr,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        13.0f,
        L"",
        textFormat_.ReleaseAndGetAddressOf());
    if (!textFormat_) {
        dwriteFactory_->CreateTextFormat(
            L"Segoe UI",
            nullptr,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            13.0f,
            L"",
            textFormat_.ReleaseAndGetAddressOf());
    }
    if (textFormat_) {
        textFormat_->SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        textFormat_->SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }

    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = OsdWindow::WndProc;
    wc.hInstance = hInst;
    wc.lpszClassName = kOsdClassName;
    wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    RegisterClassExW(&wc);

    hwnd_ = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        kOsdClassName,
        L"",
        WS_POPUP,
        0, 0, 224, 48,
        nullptr,
        nullptr,
        hInst,
        this);
    if (!hwnd_) return false;

    dpi_ = GetDpiForWindow(hwnd_);
    if (dpi_ == 0) dpi_ = 96;

    ApplyDwmTheme();
    UpdatePosition();
    return true;
}

void OsdWindow::Shutdown() {
    DiscardDeviceResources();
    if (hwnd_) {
        KillTimer(hwnd_, kHideTimerId);
        DestroyWindow(hwnd_);
        hwnd_ = nullptr;
    }
    textFormat_.Reset();
    dwriteFactory_.Reset();
    d2dFactory_.Reset();
}

void OsdWindow::ApplyDwmTheme() {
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

void OsdWindow::OnThemeChanged() {
    ApplyDwmTheme();
    if (hwnd_ && IsWindowVisible(hwnd_)) {
        InvalidateRect(hwnd_, nullptr, FALSE);
    }
}

void OsdWindow::UpdatePosition(bool queryWindowDpi) {
    if (!hwnd_) return;
    struct ReentrancyGuard {
        bool& flag;
        explicit ReentrancyGuard(bool& f) noexcept : flag(f) { flag = true; }
        ~ReentrancyGuard() { flag = false; }
    };
    ReentrancyGuard guard(inUpdatePosition_);

    POINT origin{0, 0};
    HMONITOR hMon = MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY);
    MONITORINFO mi{};
    mi.cbSize = sizeof(mi);
    GetMonitorInfoW(hMon, &mi);

    if (queryWindowDpi) {
        const UINT queriedDpi = GetDpiForWindow(hwnd_);
        if (queriedDpi != 0) {
            dpi_ = queriedDpi;
        }
    }
    if (dpi_ == 0) dpi_ = 96;
    const float scale = static_cast<float>(dpi_) / 96.0f;

    const int wPx = static_cast<int>(std::lround(kWidthDip * scale));
    const int hPx = static_cast<int>(std::lround(kHeightDip * scale));
    const int marginBottomPx = static_cast<int>(std::lround(56.0f * scale));

    const int x = mi.rcWork.left + ((mi.rcWork.right - mi.rcWork.left) - wPx) / 2;
    const int y = mi.rcWork.bottom - hPx - marginBottomPx;

    SetWindowPos(hwnd_, HWND_TOPMOST, x, y, wPx, hPx, SWP_NOACTIVATE);
    if (renderTarget_) {
        renderTarget_->Resize(D2D1::SizeU(static_cast<UINT32>(wPx), static_cast<UINT32>(hPx)));
        renderTarget_->SetDpi(static_cast<float>(dpi_), static_cast<float>(dpi_));
    }
}

void OsdWindow::ShowBrightness(int brightness) {
    if (!hwnd_) return;
    mode_ = OsdMode::Brightness;
    value_ = ClampBrightness(brightness, 0, 100);
    muted_ = false;
    UpdatePosition();
    ShowWindow(hwnd_, SW_SHOWNOACTIVATE);
    InvalidateRect(hwnd_, nullptr, FALSE);
    SetTimer(hwnd_, kHideTimerId, kHideDelayMs, nullptr);
}

void OsdWindow::ShowVolume(int volume, bool muted) {
    if (!hwnd_) return;
    mode_ = OsdMode::Volume;
    value_ = ClampBrightness(volume, 0, 100);
    muted_ = muted;
    UpdatePosition();
    ShowWindow(hwnd_, SW_SHOWNOACTIVATE);
    InvalidateRect(hwnd_, nullptr, FALSE);
    SetTimer(hwnd_, kHideTimerId, kHideDelayMs, nullptr);
}

void OsdWindow::Hide() {
    if (!hwnd_) return;
    KillTimer(hwnd_, kHideTimerId);
    ShowWindow(hwnd_, SW_HIDE);
}

void OsdWindow::EnsureDeviceResources() {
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

void OsdWindow::DiscardDeviceResources() {
    renderTarget_.Reset();
}

void OsdWindow::Paint() {
    EnsureDeviceResources();
    if (!renderTarget_) return;

    const bool light = AppsUseLightTheme();
    const D2D1_COLOR_F bgTint = backdropSupported_
        ? D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.0f)
        : (light
            ? D2D1::ColorF(0.96f * 0.95f, 0.96f * 0.95f, 0.96f * 0.95f, 0.95f)
            : D2D1::ColorF(0.12f * 0.95f, 0.12f * 0.95f, 0.12f * 0.95f, 0.95f));
    const D2D1_COLOR_F borderCol = light
        ? D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.08f)
        : D2D1::ColorF(1.0f, 1.0f, 1.0f, 0.12f);
    const D2D1_COLOR_F fgCol = light
        ? D2D1::ColorF(0.10f, 0.10f, 0.10f, 1.0f)
        : D2D1::ColorF(0.95f, 0.95f, 0.95f, 1.0f);
    const D2D1_COLOR_F trackCol = light
        ? D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.14f)
        : D2D1::ColorF(1.0f, 1.0f, 1.0f, 0.18f);
    const D2D1_COLOR_F accentCol = ColorFromRef(GetWindowsAccentColor(), 1.0f);

    renderTarget_->BeginDraw();
    renderTarget_->Clear(bgTint);

    ComPtr<ID2D1SolidColorBrush> brush;
    renderTarget_->CreateSolidColorBrush(borderCol, brush.ReleaseAndGetAddressOf());
    if (brush) {
        renderTarget_->DrawRoundedRectangle(
            D2D1::RoundedRect(D2D1::RectF(0.5f, 0.5f, kWidthDip - 0.5f, kHeightDip - 0.5f), 8.0f, 8.0f),
            brush.Get(),
            1.0f);
    }

    // Left icon (cx=24, cy=24)
    if (brush) {
        brush->SetColor(fgCol);
        const float cy = kHeightDip * 0.5f;
        if (mode_ == OsdMode::Brightness) {
            const float cx = 24.0f;
            renderTarget_->FillEllipse(D2D1::Ellipse(D2D1::Point2F(cx, cy), 4.0f, 4.0f), brush.Get());
            for (int i = 0; i < 8; ++i) {
                const float ang = static_cast<float>(i) * 0.78539816f;
                const float c = std::cos(ang);
                const float s = std::sin(ang);
                renderTarget_->DrawLine(
                    D2D1::Point2F(cx + c * 6.0f, cy + s * 6.0f),
                    D2D1::Point2F(cx + c * 8.2f, cy + s * 8.2f),
                    brush.Get(),
                    1.5f);
            }
        } else {
            // Speaker body + cone
            ComPtr<ID2D1PathGeometry> coneGeom;
            if (d2dFactory_ && SUCCEEDED(d2dFactory_->CreatePathGeometry(coneGeom.ReleaseAndGetAddressOf())) && coneGeom) {
                ComPtr<ID2D1GeometrySink> sink;
                if (SUCCEEDED(coneGeom->Open(sink.ReleaseAndGetAddressOf())) && sink) {
                    const D2D1_POINT_2F pts[] = {
                        D2D1::Point2F(19.0f, cy - 2.5f),
                        D2D1::Point2F(23.0f, cy - 6.0f),
                        D2D1::Point2F(23.0f, cy + 6.0f),
                        D2D1::Point2F(19.0f, cy + 2.5f),
                        D2D1::Point2F(16.0f, cy + 2.5f)
                    };
                    sink->BeginFigure(D2D1::Point2F(16.0f, cy - 2.5f), D2D1_FIGURE_BEGIN_FILLED);
                    sink->AddLines(pts, static_cast<UINT32>(std::size(pts)));
                    sink->EndFigure(D2D1_FIGURE_END_CLOSED);
                    sink->Close();
                    renderTarget_->FillGeometry(coneGeom.Get(), brush.Get());
                }
            }

            if (muted_) {
                renderTarget_->DrawLine(
                    D2D1::Point2F(25.5f, cy - 2.5f),
                    D2D1::Point2F(30.5f, cy + 2.5f),
                    brush.Get(),
                    1.6f);
                renderTarget_->DrawLine(
                    D2D1::Point2F(30.5f, cy - 2.5f),
                    D2D1::Point2F(25.5f, cy + 2.5f),
                    brush.Get(),
                    1.6f);
            } else if (value_ > 0) {
                auto drawWaveArc = [&](float r, float angleRad) {
                    ComPtr<ID2D1PathGeometry> arcGeom;
                    if (!d2dFactory_ || FAILED(d2dFactory_->CreatePathGeometry(arcGeom.ReleaseAndGetAddressOf())) || !arcGeom) {
                        return;
                    }
                    ComPtr<ID2D1GeometrySink> sink;
                    if (SUCCEEDED(arcGeom->Open(sink.ReleaseAndGetAddressOf())) && sink) {
                        const float originX = 23.2f;
                        const float dx = r * std::cos(angleRad);
                        const float dy = r * std::sin(angleRad);
                        sink->BeginFigure(D2D1::Point2F(originX + dx, cy - dy), D2D1_FIGURE_BEGIN_HOLLOW);
                        sink->AddArc(D2D1::ArcSegment(
                            D2D1::Point2F(originX + dx, cy + dy),
                            D2D1::SizeF(r, r),
                            0.0f,
                            D2D1_SWEEP_DIRECTION_CLOCKWISE,
                            D2D1_ARC_SIZE_SMALL));
                        sink->EndFigure(D2D1_FIGURE_END_OPEN);
                        sink->Close();
                        renderTarget_->DrawGeometry(arcGeom.Get(), brush.Get(), 1.5f);
                    }
                };
                drawWaveArc(3.2f, 0.78539816f);
                if (value_ >= 50) {
                    drawWaveArc(6.0f, 0.83775804f);
                }
            }
        }
    }

    // Track (x: 44 .. 166)
    const float trackLeft = 44.0f;
    const float trackRight = 166.0f;
    const float trackCy = kHeightDip * 0.5f;
    const float trackHalfH = 2.5f;

    if (brush) {
        brush->SetColor(trackCol);
        renderTarget_->FillRoundedRectangle(
            D2D1::RoundedRect(
                D2D1::RectF(trackLeft, trackCy - trackHalfH, trackRight, trackCy + trackHalfH),
                trackHalfH,
                trackHalfH),
            brush.Get());

        const float fillRight = trackLeft + (trackRight - trackLeft) * (static_cast<float>(value_) / 100.0f);
        if (fillRight > trackLeft) {
            if (mode_ == OsdMode::Volume && muted_) {
                D2D1_COLOR_F mutedFill = fgCol;
                mutedFill.a = 0.35f;
                brush->SetColor(mutedFill);
            } else {
                brush->SetColor(accentCol);
            }
            renderTarget_->FillRoundedRectangle(
                D2D1::RoundedRect(
                    D2D1::RectF(trackLeft, trackCy - trackHalfH, fillRight, trackCy + trackHalfH),
                    trackHalfH,
                    trackHalfH),
                brush.Get());
        }
    }

    // Percentage text (x: 170 .. 210)
    if (textFormat_ && brush) {
        brush->SetColor(fgCol);
        const std::wstring pct = std::to_wstring(value_) + L"%";
        renderTarget_->DrawTextW(
            pct.c_str(),
            static_cast<UINT32>(pct.size()),
            textFormat_.Get(),
            D2D1::RectF(170.0f, 0.0f, kWidthDip - 14.0f, kHeightDip),
            brush.Get());
    }

    const HRESULT hr = renderTarget_->EndDraw();
    if (hr == D2DERR_RECREATE_TARGET) {
        DiscardDeviceResources();
    }
}

LRESULT CALLBACK OsdWindow::WndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    OsdWindow* self = nullptr;
    if (msg == WM_NCCREATE) {
        const auto* cs = reinterpret_cast<const CREATESTRUCTW*>(lParam);
        self = reinterpret_cast<OsdWindow*>(cs->lpCreateParams);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
        self->hwnd_ = hwnd;
    } else {
        self = reinterpret_cast<OsdWindow*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    }

    if (self) {
        return self->HandleMessage(msg, wParam, lParam);
    }
    return DefWindowProcW(hwnd, msg, wParam, lParam);
}

LRESULT OsdWindow::HandleMessage(UINT msg, WPARAM wParam, LPARAM lParam) {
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
        case WM_TIMER:
            if (wParam == kHideTimerId) {
                Hide();
                return 0;
            }
            break;
        case WM_DPICHANGED: {
            const UINT newDpi = HIWORD(wParam);
            if (newDpi != 0) {
                dpi_ = newDpi;
            }
            if (!inUpdatePosition_) {
                UpdatePosition(false);
            }
            return 0;
        }
        default:
            break;
    }
    return DefWindowProcW(hwnd_, msg, wParam, lParam);
}

} // namespace luma
