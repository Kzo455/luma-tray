#include "audio/audio_controller.h"
#include "core/config.h"
#include "core/elevation.h"
#include "core/sync_engine.h"
#include "display/coalescing_queue.h"
#include "display/ddcci_backend.h"
#include "display/display_topology.h"
#include "display/hdr_backend.h"
#include "display/monitor_manager.h"
#include "display/wmi_backend.h"
#include "input/hid_listener.h"
#include "input/mouse_chord.h"
#include "ui/flyout_window.h"
#include "ui/osd_window.h"
#include "ui/startup.h"
#include "ui/tray_icon.h"

#include <cassert>
#include <cmath>
#include <cstdlib>
#include <filesystem>
#include <iostream>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

namespace {

int g_failures = 0;

#define CHECK(expr)                                                                 \
    do {                                                                            \
        if (!(expr)) {                                                              \
            std::cerr << "[FAIL] " << __FILE__ << ":" << __LINE__ << " -> " #expr   \
                      << "\n";                                                      \
            ++g_failures;                                                           \
        }                                                                           \
    } while (false)

std::vector<luma::MonitorInfo> MakeTestMonitors(int internalPct = 50, int ddcPct = 50, int hdrPct = 80) {
    luma::MonitorInfo m1{};
    m1.id = L"INTERNAL";
    m1.name = L"Laptop Panel";
    m1.isInternal = true;
    m1.backend = luma::BackendType::Wmi;
    m1.brightness = internalPct;
    m1.supportsBrightness = true;

    luma::MonitorInfo m2{};
    m2.id = L"EXT_DDC";
    m2.name = L"Dell U2723QE";
    m2.isInternal = false;
    m2.backend = luma::BackendType::DdcCi;
    m2.brightness = ddcPct;
    m2.supportsBrightness = true;

    luma::MonitorInfo m3{};
    m3.id = L"EXT_HDR";
    m3.name = L"LG OLED HDR";
    m3.isInternal = false;
    m3.backend = luma::BackendType::SdrWhiteLevel;
    m3.brightness = hdrPct;
    m3.supportsBrightness = true;

    return {m1, m2, m3};
}

void TestConfig() {
    auto def = luma::ConfigManager::CreateDefault();
    CHECK(def.syncMode == luma::SyncMode::Absolute);
    CHECK(def.hidStep == 10);
    CHECK(def.showOsd == true);
    CHECK(def.hidInspector == false);
    CHECK(def.mouseBrightnessStep == 5);
    CHECK(def.mouseVolumeStep == 2);
    CHECK(def.mouseShortcuts.size() == 2);
    if (def.mouseShortcuts.size() == 2) {
        CHECK(def.mouseShortcuts[0].button == luma::MouseButtonTrigger::XButton1);
        CHECK(def.mouseShortcuts[0].modifiers == luma::MouseMod_None);
        CHECK(def.mouseShortcuts[0].target == luma::MouseChordTarget::Brightness);
        CHECK(def.mouseShortcuts[0].stepOverride == 0);
        CHECK(def.mouseShortcuts[0].invert == false);
        CHECK(def.mouseShortcuts[1].button == luma::MouseButtonTrigger::XButton2);
        CHECK(def.mouseShortcuts[1].modifiers == luma::MouseMod_None);
        CHECK(def.mouseShortcuts[1].target == luma::MouseChordTarget::Volume);
        CHECK(def.mouseShortcuts[1].stepOverride == 0);
        CHECK(def.mouseShortcuts[1].invert == false);
    }
    CHECK(def.mouseButtonMode == luma::MouseButtonMode::Auto);
    CHECK(def.mouseLatencyLog == true);
    CHECK(def.mouseExcludedProcesses.empty());
    CHECK(def.mousePassthroughProcesses.empty());
    CHECK(def.hidBindings.size() == 2);
    CHECK(def.hidBindings[0].usagePage == 0x0C && def.hidBindings[0].usage == 0x6F && def.hidBindings[0].action == luma::HidAction::BrightnessUp);
    CHECK(def.hidBindings[1].usagePage == 0x0C && def.hidBindings[1].usage == 0x70 && def.hidBindings[1].action == luma::HidAction::BrightnessDown);

    // Custom INI parsing + clamping (legacy gamma_* keys are safely ignored)
    const std::string ini =
        "# comment\n"
        "[General]\n"
        "sync_mode = relative\n"
        "hid_step = 999\n"
        "show_osd = false\n"
        "gamma_fallback = 1\n"
        "gamma_min_brightness = 5\n"
        "hid_inspector = true\n"
        "\n"
        "[HidBindings]\n"
        "binding0 = 0xFF00, 0x0001, up, delta, 5, 0x1234, 0xABCD\n"
        "binding1 = 0x0C, 0x6F, up, button, 0, 0, 0\n";

    auto parsed = luma::ConfigManager::ParseIni(ini);
    CHECK(parsed.syncMode == luma::SyncMode::Relative);
    CHECK(parsed.hidStep == 50); // clamped
    CHECK(parsed.showOsd == false);
    CHECK(parsed.hidInspector == true);
    CHECK(parsed.hidBindings.size() == 2);
    CHECK(parsed.hidBindings[0].usagePage == 0xFF00);
    CHECK(parsed.hidBindings[0].usage == 0x0001);
    CHECK(parsed.hidBindings[0].mode == luma::HidValueMode::RelativeDelta);
    CHECK(parsed.hidBindings[0].stepOverride == 5);
    CHECK(parsed.hidBindings[0].vendorId == 0x1234);
    CHECK(parsed.hidBindings[0].productId == 0xABCD);

    // Roundtrip via SerializeIni + file save/load (ensure gamma_* is never emitted)
    const std::string serialized = luma::ConfigManager::SerializeIni(parsed);
    CHECK(serialized.find("gamma_fallback") == std::string::npos);
    CHECK(serialized.find("gamma_min_brightness") == std::string::npos);
    auto reparsed = luma::ConfigManager::ParseIni(serialized);
    CHECK(reparsed.syncMode == parsed.syncMode);
    CHECK(reparsed.hidStep == parsed.hidStep);
    CHECK(reparsed.showOsd == parsed.showOsd);
    CHECK(reparsed.hidInspector == parsed.hidInspector);
    CHECK(reparsed.hidBindings.size() == parsed.hidBindings.size());

    // File I/O roundtrip in temp folder
    const auto tempPath = std::filesystem::temp_directory_path() / "luma_tray_test_config.ini";
    std::filesystem::remove(tempPath);
    CHECK(luma::ConfigManager::SaveToFile(tempPath.wstring(), reparsed));
    luma::AppConfig loaded{};
    CHECK(luma::ConfigManager::LoadFromFile(tempPath.wstring(), loaded));
    CHECK(loaded.syncMode == luma::SyncMode::Relative);
    CHECK(loaded.hidBindings.size() == 2);
    std::filesystem::remove(tempPath);

    // Explicit empty [HidBindings] should clear bindings; missing section keeps defaults
    auto emptyBindCfg = luma::ConfigManager::ParseIni("[General]\nhid_step=7\n[HidBindings]\n");
    CHECK(emptyBindCfg.hidStep == 7);
    CHECK(emptyBindCfg.hidBindings.empty());

    auto missingBindCfg = luma::ConfigManager::ParseIni("[General]\nhid_step=7\n");
    CHECK(missingBindCfg.hidStep == 7);
    CHECK(missingBindCfg.hidBindings.size() == 2);

    // UTF-8 BOM stripped cleanly
    auto bomCfg = luma::ConfigManager::ParseIni("\xEF\xBB\xBF[General]\nsync_mode=relative\nhid_step=15\n");
    CHECK(bomCfg.syncMode == luma::SyncMode::Relative);
    CHECK(bomCfg.hidStep == 15);

    // [MouseShortcuts] arbitrary mappings, clamping, short syntax & roundtrip
    const std::string mouseIni =
        "[MouseShortcuts]\n"
        "binding0 = mouse4, volume\n"
        "binding1 = xbutton2, brightness, 12, invert\n"
        "binding2 = middle, volume, 99, 1\n"
        "binding3 = ctrl+alt+wheel, brightness, 3, 0\n"
        "binding4 = right+wheel, volume, -5, false\n"
        "binding5 = invalid_btn, brightness\n"
        "binding6 = mouse4+mouse5, volume\n"
        "binding7 = wheel, brightness\n"
        "brightness_step = 0\n"
        "volume_step = 99\n"
        "button_mode = defer\n"
        "latency_log = false\n"
        "excluded_processes = Discord.exe, \"C:\\Program Files\\Game\\cs2.exe\" , , game.exe\n"
        "passthrough_processes = valorant.exe, \"C:\\Games\\Overwatch\\Overwatch.exe\" , \n";
    auto mouseParsed = luma::ConfigManager::ParseIni(mouseIni);
    CHECK(mouseParsed.mouseShortcuts.size() == 5);
    if (mouseParsed.mouseShortcuts.size() == 5) {
        CHECK(mouseParsed.mouseShortcuts[0].button == luma::MouseButtonTrigger::XButton1);
        CHECK(mouseParsed.mouseShortcuts[0].modifiers == luma::MouseMod_None);
        CHECK(mouseParsed.mouseShortcuts[0].target == luma::MouseChordTarget::Volume);
        CHECK(mouseParsed.mouseShortcuts[0].stepOverride == 0);
        CHECK(mouseParsed.mouseShortcuts[0].invert == false);

        CHECK(mouseParsed.mouseShortcuts[1].button == luma::MouseButtonTrigger::XButton2);
        CHECK(mouseParsed.mouseShortcuts[1].target == luma::MouseChordTarget::Brightness);
        CHECK(mouseParsed.mouseShortcuts[1].stepOverride == 12);
        CHECK(mouseParsed.mouseShortcuts[1].invert == true);

        CHECK(mouseParsed.mouseShortcuts[2].button == luma::MouseButtonTrigger::Middle);
        CHECK(mouseParsed.mouseShortcuts[2].target == luma::MouseChordTarget::Volume);
        CHECK(mouseParsed.mouseShortcuts[2].stepOverride == 50); // clamped
        CHECK(mouseParsed.mouseShortcuts[2].invert == true);

        CHECK(mouseParsed.mouseShortcuts[3].button == luma::MouseButtonTrigger::None);
        CHECK(mouseParsed.mouseShortcuts[3].modifiers == (luma::MouseMod_Ctrl | luma::MouseMod_Alt));
        CHECK(mouseParsed.mouseShortcuts[3].target == luma::MouseChordTarget::Brightness);
        CHECK(mouseParsed.mouseShortcuts[3].stepOverride == 3);

        CHECK(mouseParsed.mouseShortcuts[4].button == luma::MouseButtonTrigger::Right);
        CHECK(mouseParsed.mouseShortcuts[4].target == luma::MouseChordTarget::Volume);
        CHECK(mouseParsed.mouseShortcuts[4].stepOverride == 0); // clamped from -5
    }
    CHECK(mouseParsed.mouseBrightnessStep == 1); // clamped from 0
    CHECK(mouseParsed.mouseVolumeStep == 50);    // clamped from 99
    CHECK(mouseParsed.mouseButtonMode == luma::MouseButtonMode::AlwaysDefer);
    CHECK(mouseParsed.mouseLatencyLog == false);
    CHECK(mouseParsed.mouseExcludedProcesses.size() == 3);
    if (mouseParsed.mouseExcludedProcesses.size() == 3) {
        CHECK(mouseParsed.mouseExcludedProcesses[0] == L"Discord.exe");
        CHECK(mouseParsed.mouseExcludedProcesses[1] == L"C:\\Program Files\\Game\\cs2.exe");
        CHECK(mouseParsed.mouseExcludedProcesses[2] == L"game.exe");
    }
    CHECK(mouseParsed.mousePassthroughProcesses.size() == 2);
    if (mouseParsed.mousePassthroughProcesses.size() == 2) {
        CHECK(mouseParsed.mousePassthroughProcesses[0] == L"valorant.exe");
        CHECK(mouseParsed.mousePassthroughProcesses[1] == L"C:\\Games\\Overwatch\\Overwatch.exe");
    }

    const std::string mouseSer = luma::ConfigManager::SerializeIni(mouseParsed);
    auto mouseReparsed = luma::ConfigManager::ParseIni(mouseSer);
    CHECK(mouseReparsed.mouseShortcuts.size() == mouseParsed.mouseShortcuts.size());
    for (size_t i = 0; i < mouseParsed.mouseShortcuts.size() && i < mouseReparsed.mouseShortcuts.size(); ++i) {
        CHECK(mouseReparsed.mouseShortcuts[i].button == mouseParsed.mouseShortcuts[i].button);
        CHECK(mouseReparsed.mouseShortcuts[i].modifiers == mouseParsed.mouseShortcuts[i].modifiers);
        CHECK(mouseReparsed.mouseShortcuts[i].target == mouseParsed.mouseShortcuts[i].target);
        CHECK(mouseReparsed.mouseShortcuts[i].stepOverride == mouseParsed.mouseShortcuts[i].stepOverride);
        CHECK(mouseReparsed.mouseShortcuts[i].invert == mouseParsed.mouseShortcuts[i].invert);
    }
    CHECK(mouseReparsed.mouseBrightnessStep == 1);
    CHECK(mouseReparsed.mouseVolumeStep == 50);
    CHECK(mouseReparsed.mouseButtonMode == luma::MouseButtonMode::AlwaysDefer);
    CHECK(mouseReparsed.mouseLatencyLog == false);
    CHECK(mouseReparsed.mouseExcludedProcesses == mouseParsed.mouseExcludedProcesses);
    CHECK(mouseReparsed.mousePassthroughProcesses == mouseParsed.mousePassthroughProcesses);

    // button_mode roundtrip for passthrough & auto + aliases + invalid fallback
    auto ptModeCfg = luma::ConfigManager::ParseIni("[MouseShortcuts]\nbutton_mode=passthrough\n");
    CHECK(ptModeCfg.mouseButtonMode == luma::MouseButtonMode::AlwaysPassThrough);
    auto ptModeReparsed = luma::ConfigManager::ParseIni(luma::ConfigManager::SerializeIni(ptModeCfg));
    CHECK(ptModeReparsed.mouseButtonMode == luma::MouseButtonMode::AlwaysPassThrough);

    CHECK(luma::ConfigManager::ParseIni("[MouseShortcuts]\nbutton_mode=always-defer\n").mouseButtonMode ==
          luma::MouseButtonMode::AlwaysDefer);
    CHECK(luma::ConfigManager::ParseIni("[MouseShortcuts]\nbutton_mode=always_pass_through\n").mouseButtonMode ==
          luma::MouseButtonMode::AlwaysPassThrough);
    CHECK(luma::ConfigManager::ParseIni("[MouseShortcuts]\nbutton_mode=always-pass-through\n").mouseButtonMode ==
          luma::MouseButtonMode::AlwaysPassThrough);

    auto autoModeCfg = luma::ConfigManager::ParseIni("[MouseShortcuts]\nbutton_mode=unknown_value\n");
    CHECK(autoModeCfg.mouseButtonMode == luma::MouseButtonMode::Auto);

    // Explicit disabled mouse binding roundtrips cleanly as empty
    auto disabledMouseCfg = luma::ConfigManager::ParseIni("[MouseShortcuts]\nbinding0=none,none\n");
    CHECK(disabledMouseCfg.mouseShortcuts.empty());
    auto disabledMouseRoundtrip = luma::ConfigManager::ParseIni(luma::ConfigManager::SerializeIni(disabledMouseCfg));
    CHECK(disabledMouseRoundtrip.mouseShortcuts.empty());

    // Step-only [MouseShortcuts] keeps default bindings; leading zeros on decimal steps parse as base-10
    auto stepOnlyCfg = luma::ConfigManager::ParseIni("[MouseShortcuts]\nbrightness_step=08\nvolume_step=09\n");
    CHECK(stepOnlyCfg.mouseBrightnessStep == 8);
    CHECK(stepOnlyCfg.mouseVolumeStep == 9);
    CHECK(stepOnlyCfg.mouseShortcuts.size() == 2);

    auto leadingZeroOverrideCfg = luma::ConfigManager::ParseIni("[MouseShortcuts]\nbinding0=mouse4,volume,08,0\n");
    CHECK(leadingZeroOverrideCfg.mouseShortcuts.size() == 1);
    if (leadingZeroOverrideCfg.mouseShortcuts.size() == 1) {
        CHECK(leadingZeroOverrideCfg.mouseShortcuts[0].stepOverride == 8);
    }

    // Legacy xbutton1_brightness / xbutton2_volume keys remain backward-compatible
    auto legacyCfg = luma::ConfigManager::ParseIni(
        "[MouseShortcuts]\nxbutton1_brightness=false\nxbutton2_volume=1\n");
    CHECK(legacyCfg.mouseShortcuts.size() == 1);
    if (legacyCfg.mouseShortcuts.size() == 1) {
        CHECK(legacyCfg.mouseShortcuts[0].button == luma::MouseButtonTrigger::XButton2);
        CHECK(legacyCfg.mouseShortcuts[0].target == luma::MouseChordTarget::Volume);
    }
}

void TestSyncEngineAbsoluteAndAntiLoop() {
    auto cfg = luma::ConfigManager::CreateDefault();
    luma::SyncEngine engine(cfg);
    engine.SetMonitors(MakeTestMonitors(50, 30, 80));

    // 1. Windows Quick Settings changes internal to 75 -> externals sync to 75
    auto res1 = engine.HandleInternalPowerBrightness(75, 1000);
    CHECK(res1.writes.size() == 2);
    CHECK(res1.writes[0].monitorId == L"EXT_DDC" && res1.writes[0].targetBrightness == 75);
    CHECK(res1.writes[1].monitorId == L"EXT_HDR" && res1.writes[1].targetBrightness == 75);
    CHECK(res1.shouldShowOsd == false);

    // 2. Full 0..100 range without any gamma floor clamping
    auto resLow = engine.HandleInternalPowerBrightness(5, 2000);
    CHECK(resLow.writes.size() == 2);
    CHECK(resLow.writes[0].targetBrightness == 5);
    CHECK(resLow.writes[1].targetBrightness == 5);

    // 3. HID Brightness Up (+10 from 5 -> 15) writes to ALL monitors and activates anti-loop
    auto resHid = engine.HandleHidAction(luma::HidAction::BrightnessUp, 0, 3000);
    CHECK(resHid.writes.size() == 3);
    CHECK(resHid.writes[0].monitorId == L"INTERNAL" && resHid.writes[0].targetBrightness == 15);
    CHECK(resHid.writes[1].monitorId == L"EXT_DDC" && resHid.writes[1].targetBrightness == 15);
    CHECK(resHid.writes[2].monitorId == L"EXT_HDR" && resHid.writes[2].targetBrightness == 15);
    CHECK(resHid.shouldShowOsd == true);
    CHECK(resHid.osdBrightness == 15);
    CHECK(engine.IsIgnoringInternal(3100) == true);

    // 4. Anti-feedback loop suppresses matching WMI echo within 600ms
    auto echoRes = engine.HandleInternalPowerBrightness(15, 3200);
    CHECK(echoRes.writes.empty());

    // 5. Genuine user Quick Settings jump inside window (e.g. 15 -> 90) is NOT dropped
    auto jumpRes = engine.HandleInternalPowerBrightness(90, 3300);
    CHECK(jumpRes.writes.size() == 2);
    CHECK(jumpRes.writes[0].targetBrightness == 90);
    CHECK(jumpRes.writes[1].targetBrightness == 90);

    // 6. Coincident Windows power event right before HID (no double-step!)
    auto pwrFirst = engine.HandleInternalPowerBrightness(80, 5000);
    CHECK(pwrFirst.writes.size() == 2);
    auto hidSecond = engine.HandleHidAction(luma::HidAction::BrightnessDown, 0, 5030);
    for (const auto& w : hidSecond.writes) {
        CHECK(w.monitorId != L"INTERNAL");
        CHECK(w.targetBrightness == 80);
    }
}

void TestSyncEngineRelativeAndPerMonitor() {
    auto cfg = luma::ConfigManager::CreateDefault();
    cfg.syncMode = luma::SyncMode::Relative;
    cfg.hidStep = 10;

    luma::SyncEngine engine(cfg);
    engine.SetMonitors(MakeTestMonitors(80, 40, 60));

    // HID Down (-10) preserves per-monitor offsets: 70, 30, 50
    auto res = engine.HandleHidAction(luma::HidAction::BrightnessDown, 0, 1000);
    CHECK(res.writes.size() == 3);
    CHECK(res.writes[0].targetBrightness == 70);
    CHECK(res.writes[1].targetBrightness == 30);
    CHECK(res.writes[2].targetBrightness == 50);

    // After anti-loop expires (t=2000), internal power change 70 -> 85 (+15) adds +15 to externals (45, 65)
    auto pwr = engine.HandleInternalPowerBrightness(85, 2000);
    CHECK(pwr.writes.size() == 2);
    CHECK(pwr.writes[0].targetBrightness == 45);
    CHECK(pwr.writes[1].targetBrightness == 65);

    // Single monitor slider
    auto single = engine.SetMonitorBrightness(L"EXT_DDC", 25, 3000);
    CHECK(single.writes.size() == 1);
    CHECK(single.writes[0].monitorId == L"EXT_DDC");
    CHECK(single.writes[0].targetBrightness == 25);

    // SetAllBrightness
    auto all = engine.SetAllBrightness(10, 4000);
    CHECK(all.writes.size() == 3);
    CHECK(all.writes[0].targetBrightness == 10);
    CHECK(all.writes[1].targetBrightness == 10);
    CHECK(all.writes[2].targetBrightness == 10);

    // Relative mode + coincident power + HID must NOT double-step externals!
    luma::SyncEngine relEngine(cfg);
    relEngine.SetMonitors(MakeTestMonitors(90, 50, 70));
    auto relPwr = relEngine.HandleInternalPowerBrightness(80, 5000);
    CHECK(relPwr.writes.size() == 2);
    CHECK(relPwr.writes[0].targetBrightness == 40);
    CHECK(relPwr.writes[1].targetBrightness == 60);
    auto relHid = relEngine.HandleHidAction(luma::HidAction::BrightnessDown, 0, 5030);
    CHECK(relHid.writes.empty());
    CHECK(relHid.shouldShowOsd == true);
    CHECK(relHid.osdBrightness == 80);
}

void TestHidProcessorRepeatAndCustom() {
    auto cfg = luma::ConfigManager::CreateDefault();
    cfg.hidBindings.push_back({0x0C, 0x6F, luma::HidAction::BrightnessUp, luma::HidValueMode::Button, 25, 0x1111, 0x2222});
    cfg.hidBindings.push_back({0x01, 0x37, luma::HidAction::BrightnessUp, luma::HidValueMode::RelativeDelta, 5, 0, 0});
    cfg.hidBindings.push_back({0xFF00, 0x05, luma::HidAction::BrightnessUp, luma::HidValueMode::AbsoluteValue, 0, 0, 0});

    luma::HidInputProcessor proc;
    proc.SetBindings(cfg.hidBindings);
    proc.SetInspectorEnabled(true);

    // 1. Press 0x0C:0x6F on generic keyboard (device 1) at t=1000
    luma::HidDeviceReport repPress{};
    repPress.deviceKey = 1;
    repPress.vendorId = 0x045E;
    repPress.productId = 0x0001;
    repPress.events.push_back({0x0C, 0x6F, 1, 0, 1, true, true});

    std::vector<luma::HidInspectorLogEntry> logs;
    auto a1 = proc.ProcessReport(repPress, 1000, &logs);
    CHECK(a1.size() == 1);
    CHECK(a1[0].action == luma::HidAction::BrightnessUp);
    CHECK(a1[0].stepOverride == 0);
    CHECK(logs.size() == 1);
    CHECK(proc.HasHeldDevices());

    // Duplicate held report at t=1050 should NOT fire extra step
    auto aDup = proc.ProcessReport(repPress, 1050);
    CHECK(aDup.empty());

    // Repeat timer
    CHECK(proc.TickRepeat(1399).empty());
    CHECK(proc.TickRepeat(1400).size() == 1);
    CHECK(proc.TickRepeat(1519).empty());
    CHECK(proc.TickRepeat(1520).size() == 1);

    // Per-device isolation
    luma::HidDeviceReport repOtherRelease{};
    repOtherRelease.deviceKey = 2;
    proc.ProcessReport(repOtherRelease, 1600);
    CHECK(proc.HasHeldDevices());

    // 10s safety timeout
    CHECK(proc.TickRepeat(11000).empty());
    CHECK(!proc.HasHeldDevices());

    // 2. Specific VID/PID binding
    luma::HidDeviceReport repCustom{};
    repCustom.deviceKey = 3;
    repCustom.vendorId = 0x1111;
    repCustom.productId = 0x2222;
    repCustom.events.push_back({0x0C, 0x6F, 1, 0, 1, true, true});
    auto aCustom = proc.ProcessReport(repCustom, 12000);
    CHECK(aCustom.size() == 1);
    CHECK(aCustom[0].stepOverride == 25);

    // Release device 3
    luma::HidDeviceReport repCustomRel{};
    repCustomRel.deviceKey = 3;
    proc.ProcessReport(repCustomRel, 12050);
    CHECK(!proc.HasHeldDevices());

    // 3. Rotary RelativeDelta
    luma::HidDeviceReport repDial{};
    repDial.deviceKey = 4;
    repDial.events.push_back({0x01, 0x37, 2, -127, 127, false, false});
    auto aDialUp = proc.ProcessReport(repDial, 13000);
    CHECK(aDialUp.size() == 2);
    CHECK(aDialUp[0].action == luma::HidAction::BrightnessUp);
    CHECK(aDialUp[0].stepOverride == 5);

    repDial.events[0].value = -1;
    auto aDialDown = proc.ProcessReport(repDial, 13010);
    CHECK(aDialDown.size() == 1);
    CHECK(aDialDown[0].action == luma::HidAction::BrightnessDown);

    // 4. AbsoluteValue
    luma::HidDeviceReport repAbs{};
    repAbs.deviceKey = 5;
    repAbs.events.push_back({0xFF00, 0x05, 128, 0, 255, false, false});
    auto aAbs = proc.ProcessReport(repAbs, 14000);
    CHECK(aAbs.size() == 1);
    CHECK(aAbs[0].isAbsolute == true);
    CHECK(aAbs[0].absoluteValue == 50);

    // 5. Multi-Report-ID isolation
    luma::HidDeviceReport repId1{};
    repId1.deviceKey = 99;
    repId1.reportId = 1;
    repId1.events.push_back({0x0C, 0x6F, 1, 0, 1, true, true});
    CHECK(proc.ProcessReport(repId1, 15000).size() == 1);
    CHECK(proc.HeldDeviceCount() == 1);

    luma::HidDeviceReport repId2{};
    repId2.deviceKey = 99;
    repId2.reportId = 2;
    proc.ProcessReport(repId2, 15050);
    CHECK(proc.HeldDeviceCount() == 1);
    CHECK(proc.TickRepeat(15400).size() == 1);

    proc.RemoveDevice(99);
    CHECK(!proc.HasHeldDevices());

    // 6. Signed two's-complement raw HID value decoding
    CHECK(luma::HidListener::DecodeRawUsageValue(0xFFu, -127, 8) == -1);
    CHECK(luma::HidListener::DecodeRawUsageValue(0xFEu, -127, 8) == -2);
    CHECK(luma::HidListener::DecodeRawUsageValue(0x01u, -127, 8) == 1);
    CHECK(luma::HidListener::DecodeRawUsageValue(0xFFFEu, -32768, 16) == -2);
    CHECK(luma::HidListener::DecodeRawUsageValue(0xFFu, 0, 8) == 255);

    // 7. Shared reportId with both button and value usages: release report with value events must release held button
    {
        luma::HidDeviceReport pressShared{};
        pressShared.deviceKey = 200;
        pressShared.reportId = 1;
        pressShared.includesButtonState = true;
        pressShared.events.push_back({0x0C, 0x6F, 1, 0, 1, true, true});
        pressShared.events.push_back({0x01, 0x37, 0, -127, 127, false, false});
        CHECK(proc.ProcessReport(pressShared, 20000).size() == 1);
        CHECK(proc.HasHeldDevices());

        // Value-only packet on a report that explicitly does NOT carry button state must NOT release
        luma::HidDeviceReport valueNoButtons{};
        valueNoButtons.deviceKey = 200;
        valueNoButtons.reportId = 1;
        valueNoButtons.includesButtonState = false;
        valueNoButtons.events.push_back({0x01, 0x37, 0, -127, 127, false, false});
        CHECK(proc.ProcessReport(valueNoButtons, 20020).empty());
        CHECK(proc.HasHeldDevices());

        // Release report on shared reportId containing value usage and 0 pressed buttons MUST release
        luma::HidDeviceReport releaseShared{};
        releaseShared.deviceKey = 200;
        releaseShared.reportId = 1;
        releaseShared.includesButtonState = true;
        releaseShared.events.push_back({0x01, 0x37, 0, -127, 127, false, false});
        CHECK(proc.ProcessReport(releaseShared, 20050).empty());
        CHECK(!proc.HasHeldDevices());
    }
}

void TestCoalescingQueue() {
    luma::CoalescingQueue q;
    q.PushBrightness(L"MON_A", 10);
    q.PushBrightness(L"MON_B", 40);
    q.PushBrightness(L"MON_A", 35);
    q.PushBrightness(L"MON_A", 85);
    q.PushBrightness(L"MON_B", 60);
    q.PushRefresh();
    q.PushRefresh();

    CHECK(q.PendingWriteCount() == 2);

    bool stop = false;
    bool refresh = false;
    std::vector<luma::BrightnessCommand> writes;
    const bool cont = q.WaitAndPopBatch(stop, refresh, writes);

    CHECK(cont == true);
    CHECK(stop == false);
    CHECK(refresh == true);
    CHECK(writes.size() == 2);
    CHECK(writes[0].monitorId == L"MON_A" && writes[0].targetBrightness == 85);
    CHECK(writes[1].monitorId == L"MON_B" && writes[1].targetBrightness == 60);

    // Stop test with consumer thread
    bool stoppedObserved = false;
    std::thread consumer([&]() {
        bool s = false, r = false;
        std::vector<luma::BrightnessCommand> w;
        const bool ok = q.WaitAndPopBatch(s, r, w);
        stoppedObserved = (!ok && s);
    });
    q.PushStop();
    consumer.join();
    CHECK(stoppedObserved == true);

    // Reset allows reuse after stop
    q.Reset();
    q.PushRefresh();
    CHECK(q.WaitAndPopBatch(stop, refresh, writes) == true);
    CHECK(stop == false && refresh == true);
}

void TestDisplayTopologyAndWmiMatching() {
    CHECK(luma::WmiBackend::MatchesDevicePath(
        L"DISPLAY\\BOE08B4\\4&1a2b3c&0&UID8388688_0",
        L"\\\\?\\DISPLAY#BOE08B4#4&1a2b3c&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"));
    CHECK(!luma::WmiBackend::MatchesDevicePath(
        L"DISPLAY\\BOE08B4\\4&1a2b3c&0&UID8388688_0",
        L"\\\\?\\DISPLAY#DELA1B2#5&9999&0&UID1234#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"));
    // Regression: no bidirectional substring collision (UID8 vs UID80) and no _digits stripping on devicePath
    CHECK(!luma::WmiBackend::MatchesDevicePath(
        L"DISPLAY\\BOE08B4\\4&1a2b3c&0&UID8_0",
        L"\\\\?\\DISPLAY#BOE08B4#4&1a2b3c&0&UID80#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"));
    CHECK(!luma::WmiBackend::MatchesDevicePath(
        L"DISPLAY\\BOE08B4\\4&1a2b3c&0&UID8_0",
        L"\\\\?\\DISPLAY#BOE08B4#4&1a2b3c&0&UID8_1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"));
    CHECK(!luma::WmiBackend::MatchesDevicePath(L"", L"\\\\?\\DISPLAY#BOE08B4#1"));

    CHECK(luma::DisplayTopology::IsInternalOutputTechnology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL));
    CHECK(luma::DisplayTopology::IsInternalOutputTechnology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED));
    CHECK(!luma::DisplayTopology::IsInternalOutputTechnology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI));
    CHECK(!luma::DisplayTopology::IsInternalOutputTechnology(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL));

    // DeviceKey normalization & Model ID extraction (Twinkle Tray style)
    CHECK(luma::DisplayTopology::NormalizeDeviceKey(
              L"\\\\?\\DISPLAY#DELA1B2#5&1A2B3C&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}") ==
          L"\\\\?\\display#dela1b2#5&1a2b3c&0&uid4352");
    CHECK(luma::DisplayTopology::ExtractModelId(
              L"\\\\?\\DISPLAY#FUS087C#5&1a2b&0&UID123#{guid}") == L"FUS087C");
    CHECK(luma::DisplayTopology::ExtractModelId(L"\\\\.\\DISPLAY1") == L"");

    // Live enumeration sanity
    auto displays = luma::DisplayTopology::EnumerateActiveDisplays();
    for (const auto& d : displays) {
        CHECK(!d.id.empty());
        CHECK(!d.friendlyName.empty());
        CHECK(!d.deviceKey.empty());
    }

    // Live DDC/CI EnumerateAndProbe sanity (read-only probe, must not crash or leak handles)
    luma::DdcCiBackend ddc;
    auto probed = ddc.EnumerateAndProbe(displays);
    for (const auto& [id, pct] : probed) {
        CHECK(!id.empty());
        CHECK(pct >= 0 && pct <= 100);
    }
    ddc.Clear();

    // WMI uint16[] SAFEARRAY decoding (VT_ARRAY|VT_I4 and VT_ARRAY|VT_UI2) + live EnumerateFriendlyNames
    {
        auto makeSafeArrayTest = [](VARTYPE vt, const std::vector<LONG>& codes) {
            SAFEARRAYBOUND bound{static_cast<ULONG>(codes.size()), 0};
            SAFEARRAY* psa = SafeArrayCreate(vt, 1, &bound);
            CHECK(psa != nullptr);
            for (LONG i = 0; i < static_cast<LONG>(codes.size()); ++i) {
                if (vt == VT_I4) {
                    LONG v = codes[i];
                    CHECK(SUCCEEDED(SafeArrayPutElement(psa, &i, &v)));
                } else if (vt == VT_UI2) {
                    USHORT v = static_cast<USHORT>(codes[i]);
                    CHECK(SUCCEEDED(SafeArrayPutElement(psa, &i, &v)));
                }
            }
            VARIANT var{};
            VariantInit(&var);
            var.vt = static_cast<VARTYPE>(VT_ARRAY | vt);
            var.parray = psa;
            return var;
        };

        // Regression test: WmiMonitorID.UserFriendlyName returns VT_ARRAY|VT_I4 (4-byte elements)
        VARIANT vI4 = makeSafeArrayTest(VT_I4, {'2', '4', 'B', '3', '6', 'X', 'E', 0, 0});
        CHECK(luma::WmiBackend::DecodeUint16SafeArray(vI4) == L"24B36XE");
        VariantClear(&vI4);

        VARIANT vU16 = makeSafeArrayTest(VT_UI2, {'D', 'e', 'l', 'l', ' ', 0});
        CHECK(luma::WmiBackend::DecodeUint16SafeArray(vU16) == L"Dell");
        VariantClear(&vU16);

        VARIANT vEmpty{};
        VariantInit(&vEmpty);
        CHECK(luma::WmiBackend::DecodeUint16SafeArray(vEmpty).empty());

        luma::ComInitGuard comInit(COINIT_MULTITHREADED);
        luma::WmiBackend wmi;
        auto names = wmi.EnumerateFriendlyNames();
        for (const auto& entry : names) {
            CHECK(!entry.instanceName.empty());
            CHECK(!entry.friendlyName.empty());
        }
    }
}

void TestTwinkleTrayExternalMonitorMatchingAndRules() {
    // 1. Tier 1: Unambiguous description match even if QueryDisplayConfig order differs from physical monitor order
    {
        std::vector<luma::PhysicalMonitorCandidate> phys = {
            {L"\\\\.\\DISPLAY1", 0, L"Dell U2723QE", false},
            {L"\\\\.\\DISPLAY1", 1, L"LG UltraGear", false},
        };
        std::vector<luma::DisplayTargetInfo> targets = {
            {L"id_lg", L"LG UltraGear", L"\\\\.\\DISPLAY1", L"", L"\\\\?\\display#gsm5b00#1", nullptr, {}, 1, false},
            {L"id_dell", L"Dell U2723QE", L"\\\\.\\DISPLAY1", L"", L"\\\\?\\display#del41d9#2", nullptr, {}, 2, false},
        };
        std::vector<luma::DisplayDeviceEntry> devs = {
            {L"\\\\.\\DISPLAY1", L"\\\\.\\DISPLAY1\\Monitor0", L"", L"\\\\?\\display#gsm5b00#1"},
            {L"\\\\.\\DISPLAY1", L"\\\\.\\DISPLAY1\\Monitor1", L"", L"\\\\?\\display#del41d9#2"},
        };

        auto matched = luma::MatchPhysicalMonitorsToTargets(phys, targets, devs);
        CHECK(matched.size() == 2);
        if (matched.size() == 2) {
            const auto& m0 = matched[0];
            const auto& m1 = matched[1];
            CHECK(m0.has_value());
            if (m0.has_value()) {
                CHECK(m0->deviceKey == L"\\\\?\\display#del41d9#2");
                CHECK(m0->matchMethod == L"description");
            }
            CHECK(m1.has_value());
            if (m1.has_value()) {
                CHECK(m1->deviceKey == L"\\\\?\\display#gsm5b00#1");
                CHECK(m1->matchMethod == L"description");
            }
        }
    }

    // 2. Ambiguous duplicate descriptions on same HMONITOR -> falls back to Tier 2 (DISPLAY_DEVICE order)
    //    and accurately separates cloned internal panel vs external monitor!
    {
        std::vector<luma::PhysicalMonitorCandidate> phys = {
            {L"\\\\.\\DISPLAY1", 0, L"Generic PnP Monitor", true},
            {L"\\\\.\\DISPLAY1", 1, L"Generic PnP Monitor", true},
        };
        std::vector<luma::DisplayTargetInfo> targets = {
            {L"id_ext", L"Generic PnP Monitor", L"\\\\.\\DISPLAY1", L"", L"\\\\?\\display#del1234#ext", nullptr, {}, 1, false},
            {L"id_int", L"Generic PnP Monitor", L"\\\\.\\DISPLAY1", L"", L"\\\\?\\display#boe08b4#int", nullptr, {}, 2, true},
        };
        std::vector<luma::DisplayDeviceEntry> devs = {
            {L"\\\\.\\DISPLAY1", L"\\\\.\\DISPLAY1\\Monitor0", L"", L"\\\\?\\display#boe08b4#int"},
            {L"\\\\.\\DISPLAY1", L"\\\\.\\DISPLAY1\\Monitor1", L"", L"\\\\?\\display#del1234#ext"},
        };

        auto matched = luma::MatchPhysicalMonitorsToTargets(phys, targets, devs);
        CHECK(matched.size() == 2);
        if (matched.size() == 2) {
            const auto& m0 = matched[0];
            const auto& m1 = matched[1];
            CHECK(m0.has_value());
            if (m0.has_value()) {
                CHECK(m0->deviceKey == L"\\\\?\\display#boe08b4#int");
                CHECK(m0->matchMethod == L"display_device");
            }
            CHECK(m1.has_value());
            if (m1.has_value()) {
                CHECK(m1->deviceKey == L"\\\\?\\display#del1234#ext");
                CHECK(m1->matchMethod == L"display_device");
            }
        }
    }

    // 3. Tier 3: QueryDisplayConfig index fallback when EnumDisplayDevices has no entry
    {
        std::vector<luma::PhysicalMonitorCandidate> phys = {
            {L"\\\\.\\DISPLAY2", 0, L"", false},
        };
        std::vector<luma::DisplayTargetInfo> targets = {
            {L"id_2", L"ASUS VG27A", L"\\\\.\\DISPLAY2", L"", L"\\\\?\\display#aus27a1#1", nullptr, {}, 3, false},
        };
        auto matched = luma::MatchPhysicalMonitorsToTargets(phys, targets, {});
        CHECK(matched.size() == 1);
        if (matched.size() == 1) {
            const auto& m0 = matched[0];
            CHECK(m0.has_value());
            if (m0.has_value()) {
                CHECK(m0->deviceKey == L"\\\\?\\display#aus27a1#1");
                CHECK(m0->matchMethod == L"qdc_index");
            }
        }
    }

    // 4. VCP code candidate ordering & known monitor rules
    auto defCodes = luma::DdcCiBackend::CandidateBrightnessVcpCodes(L"DELA1B2");
    CHECK(defCodes.size() == 3 && defCodes[0] == 0x10 && defCodes[1] == 0x13 && defCodes[2] == 0x6B);
    auto fus6b = luma::DdcCiBackend::CandidateBrightnessVcpCodes(L"FUS087C");
    CHECK(!fus6b.empty() && fus6b[0] == 0x6B);
    auto fus13 = luma::DdcCiBackend::CandidateBrightnessVcpCodes(L"FUS06AB");
    CHECK(!fus13.empty() && fus13[0] == 0x13);
    CHECK(luma::DdcCiBackend::ShouldPreferLowLevelVcp(L"FUS087C"));
    CHECK(luma::DdcCiBackend::ShouldPreferLowLevelVcp(L"FUS06AB"));
    CHECK(luma::DdcCiBackend::ShouldPreferLowLevelVcp(L"SPT0ACD"));
    CHECK(!luma::DdcCiBackend::ShouldPreferLowLevelVcp(L"DELA1B2"));

    // 5. Transient vs permanent DDC error classification
    CHECK(luma::DdcCiBackend::IsTransientDdcError(0xC0262582u)); // I2C transmit
    CHECK(luma::DdcCiBackend::IsTransientDdcError(0xC0262583u)); // I2C receive
    CHECK(luma::DdcCiBackend::IsTransientDdcError(0xC026258Bu)); // invalid checksum
    CHECK(!luma::DdcCiBackend::IsTransientDdcError(0xC0262580u)); // I2C not supported
    CHECK(!luma::DdcCiBackend::IsTransientDdcError(0xC0262584u)); // VCP unsupported
    CHECK(luma::DdcCiBackend::IsInvalidHandleDdcError(0xC026258Cu));
    CHECK(luma::DdcCiBackend::IsInvalidHandleDdcError(0xC026258Du));

    // 6. HDR SDR White Level nits <-> percentage math (80..480 nits, step 4)
    CHECK(luma::HdrSdrBackend::PercentToNits(0) == 80);
    CHECK(luma::HdrSdrBackend::PercentToNits(50) == 280);
    CHECK(luma::HdrSdrBackend::PercentToNits(100) == 480);
    CHECK(luma::HdrSdrBackend::NitsToPercent(80) == 0);
    CHECK(luma::HdrSdrBackend::NitsToPercent(280) == 50);
    CHECK(luma::HdrSdrBackend::NitsToPercent(480) == 100);
    CHECK(luma::HdrSdrBackend::NitsToPercent(40) == 0);
    CHECK(luma::HdrSdrBackend::NitsToPercent(600) == 100);
}

void TestEdgeCases() {
    auto cfg = luma::ConfigManager::CreateDefault();
    luma::SyncEngine emptyEngine(cfg);
    CHECK(emptyEngine.HandleHidAction(luma::HidAction::BrightnessUp, 0, 1000).writes.empty());
    CHECK(emptyEngine.HandleInternalPowerBrightness(50, 1000).writes.empty());
    CHECK(emptyEngine.SetAllBrightness(50, 1000).writes.empty());
    CHECK(emptyEngine.SetMonitorBrightness(L"NONEXISTENT", 50, 1000).writes.empty());

    // Boundary clamping 0% and 100%
    emptyEngine.SetMonitors(MakeTestMonitors(0, 0, 0));
    auto downAtZero = emptyEngine.HandleHidAction(luma::HidAction::BrightnessDown, 0, 2000);
    CHECK(downAtZero.writes.size() == 3);
    CHECK(downAtZero.writes[0].targetBrightness == 0);
    CHECK(downAtZero.writes[1].targetBrightness == 0);
    CHECK(downAtZero.writes[2].targetBrightness == 0);

    emptyEngine.SetMonitors(MakeTestMonitors(100, 100, 100));
    auto upAtHundred = emptyEngine.HandleHidAction(luma::HidAction::BrightnessUp, 0, 3000);
    CHECK(upAtHundred.writes.size() == 3);
    CHECK(upAtHundred.writes[0].targetBrightness == 100);
    CHECK(upAtHundred.writes[1].targetBrightness == 100);
    CHECK(upAtHundred.writes[2].targetBrightness == 100);

    // Inspector disabled produces zero log entries
    luma::HidInputProcessor proc;
    proc.SetBindings(cfg.hidBindings);
    proc.SetInspectorEnabled(false);
    luma::HidDeviceReport rep{};
    rep.deviceKey = 1;
    rep.events.push_back({0x0C, 0x6F, 1, 0, 1, true, true});
    std::vector<luma::HidInspectorLogEntry> logs;
    auto acts = proc.ProcessReport(rep, 1000, &logs);
    CHECK(acts.size() == 1);
    CHECK(logs.empty());

    // Desktop PC without internal monitor ignores HandleInternalPowerBrightness
    luma::MonitorInfo extOnly{};
    extOnly.id = L"EXT_ONLY";
    extOnly.isInternal = false;
    extOnly.backend = luma::BackendType::DdcCi;
    extOnly.brightness = 65;
    extOnly.supportsBrightness = true;
    luma::SyncEngine desktopEngine(cfg);
    desktopEngine.SetMonitors({extOnly});
    CHECK(desktopEngine.HandleInternalPowerBrightness(25, 1000).writes.empty());
    CHECK(desktopEngine.Monitors()[0].brightness == 65);

    // Unsupported external monitor (BackendType::None) is NEVER given writes or overlay fallback
    luma::MonitorInfo unsupported{};
    unsupported.id = L"EXT_UNSUPPORTED";
    unsupported.isInternal = false;
    unsupported.backend = luma::BackendType::None;
    unsupported.brightness = 50;
    unsupported.supportsBrightness = false;
    desktopEngine.SetMonitors({extOnly, unsupported});
    auto hidRes = desktopEngine.HandleHidAction(luma::HidAction::BrightnessDown, 10, 2000);
    CHECK(hidRes.writes.size() == 1);
    CHECK(hidRes.writes[0].monitorId == L"EXT_ONLY");
    CHECK(hidRes.writes[0].targetBrightness == 55);
}

void TestFlyoutWindowDpiAndLayout() {
    luma::ComInitGuard comInit(COINIT_APARTMENTTHREADED);
    HINSTANCE hInst = GetModuleHandleW(nullptr);
    std::wstring lastMonId;
    int lastBrightness = -1;
    luma::FlyoutWindow::Callbacks fcb{};
    fcb.onSetMonitorBrightness = [&](const std::wstring& id, int val) {
        lastMonId = id;
        lastBrightness = val;
    };
    luma::FlyoutWindow flyout;
    CHECK(flyout.Initialize(hInst, std::move(fcb)));
    CHECK(flyout.Hwnd() != nullptr);

    auto cfg = luma::ConfigManager::CreateDefault();
    cfg.mouseBrightnessStep = 12;
    flyout.UpdateData(MakeTestMonitors(50, 60, 70), cfg);

    RECT rcBefore{};
    CHECK(GetWindowRect(flyout.Hwnd(), &rcBefore));
    const UINT baseDpi = flyout.Dpi();
    CHECK(baseDpi >= 96);
    const int expectedBaseW = static_cast<int>(std::lround(360.0f * (static_cast<float>(baseDpi) / 96.0f)));
    CHECK((rcBefore.right - rcBefore.left) == expectedBaseW);

    HMONITOR hMon = MonitorFromPoint(POINT{0, 0}, MONITOR_DEFAULTTOPRIMARY);
    MONITORINFO mi{};
    mi.cbSize = sizeof(mi);
    CHECK(GetMonitorInfoW(hMon, &mi));
    RECT anchor{mi.rcWork.right - 40, mi.rcWork.bottom - 20, mi.rcWork.right - 10, mi.rcWork.bottom};
    flyout.ShowNearAnchor(&anchor);
    CHECK(flyout.IsVisible());

    const UINT testDpi = 144;
    SendMessageW(flyout.Hwnd(), WM_DPICHANGED, MAKEWPARAM(testDpi, testDpi), 0);
    CHECK(flyout.Dpi() == testDpi);

    RECT rcScaled{};
    CHECK(GetWindowRect(flyout.Hwnd(), &rcScaled));
    CHECK((rcScaled.right - rcScaled.left) == 540);
    CHECK(rcScaled.right <= mi.rcWork.right);
    CHECK(rcScaled.bottom <= mi.rcWork.bottom);

    // Wheel over first monitor row respects configured mouseBrightnessStep (12)
    const int wheelX = (rcScaled.left + rcScaled.right) / 2;
    const int wheelY = rcScaled.top + static_cast<int>(std::lround(75.0f * (static_cast<float>(testDpi) / 96.0f)));
    SendMessageW(flyout.Hwnd(), WM_MOUSEWHEEL, MAKEWPARAM(0, WHEEL_DELTA), MAKELPARAM(wheelX, wheelY));
    CHECK(lastMonId == L"INTERNAL");
    CHECK(lastBrightness == 62);

    // Empty monitors list updates layout without crashing
    flyout.UpdateData({}, cfg);
    CHECK(flyout.IsVisible());

    // Regression: mid-drag monitor reordering/removal preserves dragged monitor ID and never leaks SetCapture
    {
        auto threeMons = MakeTestMonitors(50, 60, 70);
        flyout.UpdateData(threeMons, cfg);
        const RECT rcDrag{};
        (void)rcDrag;
        const float dragScale = static_cast<float>(flyout.Dpi()) / 96.0f;
        const float row1CenterY = (52.0f + 72.0f + 46.0f) * dragScale;
        const float midSliderX = 190.0f * dragScale;
        SendMessageW(flyout.Hwnd(), WM_LBUTTONDOWN, MK_LBUTTON,
                     MAKELPARAM(static_cast<int>(std::lround(midSliderX)),
                                static_cast<int>(std::lround(row1CenterY))));
        CHECK(flyout.DraggingSliderIndexForTest() == 1);
        CHECK(flyout.DraggingMonitorIdForTest() == L"EXT_DDC");
        CHECK(GetCapture() == flyout.Hwnd());

        // Remove earlier monitor (INTERNAL) while dragging EXT_DDC -> index shifts 1 -> 0, target stays EXT_DDC
        flyout.UpdateData({threeMons[1], threeMons[2]}, cfg);
        CHECK(flyout.DraggingSliderIndexForTest() == 0);
        CHECK(flyout.DraggingMonitorIdForTest() == L"EXT_DDC");
        lastMonId.clear();
        SendMessageW(flyout.Hwnd(), WM_MOUSEMOVE, MK_LBUTTON,
                     MAKELPARAM(static_cast<int>(std::lround(midSliderX + 10.0f * dragScale)),
                                static_cast<int>(std::lround(row1CenterY))));
        CHECK(lastMonId == L"EXT_DDC");

        // Remove dragged monitor (EXT_DDC) mid-drag -> clears drag state & releases SetCapture
        flyout.UpdateData({threeMons[2]}, cfg);
        CHECK(flyout.DraggingSliderIndexForTest() == -1);
        CHECK(flyout.DraggingMonitorIdForTest().empty());
        CHECK(GetCapture() != flyout.Hwnd());

        // WM_CAPTURECHANGED clears drag state cleanly
        flyout.UpdateData(threeMons, cfg);
        SendMessageW(flyout.Hwnd(), WM_LBUTTONDOWN, MK_LBUTTON,
                     MAKELPARAM(static_cast<int>(std::lround(midSliderX)),
                                static_cast<int>(std::lround(row1CenterY))));
        CHECK(flyout.DraggingSliderIndexForTest() == 1);
        SendMessageW(flyout.Hwnd(), WM_CAPTURECHANGED, 0, 0);
        CHECK(flyout.DraggingSliderIndexForTest() == -1);
        CHECK(flyout.DraggingMonitorIdForTest().empty());
        if (GetCapture() == flyout.Hwnd()) {
            ReleaseCapture();
        }
    }

    flyout.Hide();
    CHECK(!flyout.IsVisible());

    // Regression: WM_CLOSE (e.g. Alt+F4) hides flyout instead of destroying its HWND
    flyout.ShowNearAnchor(&anchor);
    CHECK(flyout.IsVisible());
    SendMessageW(flyout.Hwnd(), WM_CLOSE, 0, 0);
    CHECK(!flyout.IsVisible());
    CHECK(IsWindow(flyout.Hwnd()) != FALSE);
    flyout.ShowNearAnchor(&anchor);
    CHECK(flyout.IsVisible());
    flyout.Hide();

    flyout.Shutdown();
    CHECK(flyout.Hwnd() == nullptr);
}

void TestHidListenerRegisterUnregister() {
    HINSTANCE hInst = GetModuleHandleW(nullptr);
    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = DefWindowProcW;
    wc.hInstance = hInst;
    wc.lpszClassName = L"LumaTray_TestHidHost";
    RegisterClassExW(&wc);

    HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, hInst, nullptr);
    CHECK(hwnd != nullptr);

    auto cfg = luma::ConfigManager::CreateDefault();
    luma::HidListener listener;
    CHECK(listener.Initialize(hwnd, cfg, [](const luma::HidTriggeredAction&) {}));

    cfg.hidInspector = true;
    listener.UpdateConfig(cfg);
    cfg.hidInspector = false;
    listener.UpdateConfig(cfg);

    listener.Shutdown();
    DestroyWindow(hwnd);
    UnregisterClassW(wc.lpszClassName, hInst);
}

void TestMonitorManagerLiveRefresh() {
    HINSTANCE hInst = GetModuleHandleW(nullptr);
    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = DefWindowProcW;
    wc.hInstance = hInst;
    wc.lpszClassName = L"LumaTray_TestMgrHost";
    RegisterClassExW(&wc);

    HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, hInst, nullptr);
    CHECK(hwnd != nullptr);

    luma::MonitorManager mgr;
    mgr.Start(hwnd);

    // Pump messages briefly until WM_APP_MONITORS_UPDATED arrives (or timeout 5s)
    bool updated = false;
    const ULONGLONG deadline = GetTickCount64() + 5000;
    while (GetTickCount64() < deadline) {
        MSG msg{};
        while (PeekMessageW(&msg, hwnd, 0, 0, PM_REMOVE)) {
            if (msg.message == luma::WM_APP_MONITORS_UPDATED) {
                updated = true;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if (updated) break;
        Sleep(20);
    }

    CHECK(updated);
    auto snap = mgr.GetMonitorsSnapshot();
    for (const auto& m : snap) {
        CHECK(!m.id.empty());
        CHECK(!m.name.empty());
    }

    mgr.Stop();
    DestroyWindow(hwnd);
    UnregisterClassW(wc.lpszClassName, hInst);
}

void TestMonitorManagerWorkerWriteFailureAndSeqRace() {
    HINSTANCE hInst = GetModuleHandleW(nullptr);
    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = DefWindowProcW;
    wc.hInstance = hInst;
    wc.lpszClassName = L"LumaTray_TestMgrWriteHost";
    RegisterClassExW(&wc);

    HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, hInst, nullptr);
    CHECK(hwnd != nullptr);

    auto waitForUpdateMsg = [&](DWORD timeoutMs) -> bool {
        const ULONGLONG deadline = GetTickCount64() + timeoutMs;
        while (GetTickCount64() < deadline) {
            MSG msg{};
            while (PeekMessageW(&msg, hwnd, 0, 0, PM_REMOVE)) {
                if (msg.message == luma::WM_APP_MONITORS_UPDATED) {
                    return true;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            Sleep(10);
        }
        return false;
    };

    // 1. Hardware write failure (ok == false) reverts pending write and notifies UI via WM_APP_MONITORS_UPDATED
    {
        std::atomic<bool> allowWrite{true};
        std::atomic<int> writeCalls{0};
        luma::MonitorManager mgr;
        mgr.StartWithTestMonitorsForTest(
            hwnd,
            MakeTestMonitors(50, 40, 60),
            [&](const luma::MonitorInfo&, int) {
                ++writeCalls;
                return allowWrite.load();
            });

        // Successful write updates snapshot cleanly without posting revert notification
        mgr.EnqueueWrites({{L"EXT_DDC", 75, luma::BackendType::DdcCi}});
        const ULONGLONG okDeadline = GetTickCount64() + 2000;
        while (writeCalls.load() < 1 && GetTickCount64() < okDeadline) {
            Sleep(10);
        }
        Sleep(30);
        CHECK(writeCalls.load() == 1);
        auto snapOk = mgr.GetMonitorsSnapshot();
        CHECK(snapOk[1].brightness == 75);
        CHECK(!waitForUpdateMsg(50));

        // Failing write (ok == false) clears pending write, notifies UI, and reverts snapshot back to 75
        allowWrite.store(false);
        mgr.EnqueueWrites({{L"EXT_DDC", 20, luma::BackendType::DdcCi}});
        CHECK(waitForUpdateMsg(2000));
        CHECK(writeCalls.load() == 2);
        auto snapFail = mgr.GetMonitorsSnapshot();
        CHECK(snapFail[1].brightness == 75);

        mgr.Stop();
    }

    // 2. Concurrent superseding write (seq race): newer EnqueueWrites while slow first write fails
    //    must preserve the newer pending target in GetMonitorsSnapshot() until the newer write finishes.
    {
        std::atomic<int> callNum{0};
        std::atomic<bool> enteredFirst{false};
        std::atomic<bool> releaseFirst{false};
        int observedDuringRace = -1;

        luma::MonitorManager mgr;
        mgr.StartWithTestMonitorsForTest(
            hwnd,
            MakeTestMonitors(50, 40, 60),
            [&](const luma::MonitorInfo&, int target) {
                const int n = ++callNum;
                if (n == 1) {
                    enteredFirst.store(true);
                    while (!releaseFirst.load()) {
                        Sleep(5);
                    }
                    return false; // First write (70) fails!
                }
                return target == 90; // Second write (90) succeeds!
            });

        mgr.EnqueueWrites({{L"EXT_DDC", 70, luma::BackendType::DdcCi}});
        const ULONGLONG enterDeadline = GetTickCount64() + 2000;
        while (!enteredFirst.load() && GetTickCount64() < enterDeadline) {
            Sleep(5);
        }
        CHECK(enteredFirst.load());

        // Supersede while first write is in flight
        mgr.EnqueueWrites({{L"EXT_DDC", 90, luma::BackendType::DdcCi}});
        releaseFirst.store(true);

        // Give worker time to complete both writes and check snapshot stays 90
        const ULONGLONG doneDeadline = GetTickCount64() + 2000;
        while (callNum.load() < 2 && GetTickCount64() < doneDeadline) {
            Sleep(10);
        }
        Sleep(30);
        observedDuringRace = mgr.GetMonitorsSnapshot()[1].brightness;
        CHECK(callNum.load() == 2);
        CHECK(observedDuringRace == 90);
        // First write failure was superseded so it must NOT have posted a spurious revert notification
        CHECK(!waitForUpdateMsg(50));

        mgr.Stop();
    }

    DestroyWindow(hwnd);
    UnregisterClassW(wc.lpszClassName, hInst);
}

void TestTrayWheelAndDeltaSync() {
    // 1. WheelDeltaAccumulator: standard notches, fractional high-res wheel, direction reversal, reset
    {
        luma::WheelDeltaAccumulator acc;
        CHECK(acc.Accumulate(0) == 0);
        CHECK(acc.Accumulate(WHEEL_DELTA) == 5);
        CHECK(acc.Remainder() == 0);
        CHECK(acc.Accumulate(-WHEEL_DELTA) == -5);
        CHECK(acc.Remainder() == 0);
        CHECK(acc.Accumulate(WHEEL_DELTA * 2) == 10);
        CHECK(acc.Remainder() == 0);

        // Precision / high-res wheel accumulation
        CHECK(acc.Accumulate(40) == 0);
        CHECK(acc.Remainder() == 40);
        CHECK(acc.Accumulate(40) == 0);
        CHECK(acc.Remainder() == 80);
        CHECK(acc.Accumulate(40) == 5);
        CHECK(acc.Remainder() == 0);

        // Reversing direction discards stale partial remainder so first notch responds immediately
        CHECK(acc.Accumulate(80) == 0);
        CHECK(acc.Remainder() == 80);
        CHECK(acc.Accumulate(-WHEEL_DELTA) == -5);
        CHECK(acc.Remainder() == 0);

        acc.Accumulate(60);
        CHECK(acc.Remainder() == 60);
        acc.Reset();
        CHECK(acc.Remainder() == 0);
    }

    // 2. SyncEngine::AdjustBrightnessByDelta (Absolute, Relative, clamping, anti-loop, empty)
    {
        auto cfg = luma::ConfigManager::CreateDefault();
        luma::SyncEngine absEngine(cfg);
        CHECK(absEngine.AdjustBrightnessByDelta(5, 1000).writes.empty());
        CHECK(absEngine.AdjustBrightnessByDelta(5, 1000).shouldShowOsd == false);

        absEngine.SetMonitors(MakeTestMonitors(50, 30, 80));
        CHECK(absEngine.AdjustBrightnessByDelta(0, 1000).writes.empty());

        auto up = absEngine.AdjustBrightnessByDelta(5, 2000);
        CHECK(up.writes.size() == 3);
        CHECK(up.writes[0].targetBrightness == 55);
        CHECK(up.writes[1].targetBrightness == 55);
        CHECK(up.writes[2].targetBrightness == 55);
        CHECK(up.shouldShowOsd == true);
        CHECK(up.osdBrightness == 55);
        CHECK(absEngine.IsIgnoringInternal(2100) == true);
        CHECK(absEngine.HandleInternalPowerBrightness(55, 2100).writes.empty());

        // Boundary at 100: skips redundant writes, still reports OSD 100%, does NOT trigger spurious anti-loop
        absEngine.SetMonitors(MakeTestMonitors(100, 100, 100));
        auto atMax = absEngine.AdjustBrightnessByDelta(5, 3000);
        CHECK(atMax.writes.empty());
        CHECK(atMax.shouldShowOsd == true);
        CHECK(atMax.osdBrightness == 100);
        CHECK(!absEngine.IsIgnoringInternal(3100));

        // Boundary at 0: skips redundant writes, still reports OSD 0%, does NOT trigger spurious anti-loop
        absEngine.SetMonitors(MakeTestMonitors(0, 0, 0));
        auto atMin = absEngine.AdjustBrightnessByDelta(-5, 4000);
        CHECK(atMin.writes.empty());
        CHECK(atMin.shouldShowOsd == true);
        CHECK(atMin.osdBrightness == 0);
        CHECK(!absEngine.IsIgnoringInternal(4100));

        // Relative mode preserves offsets
        cfg.syncMode = luma::SyncMode::Relative;
        cfg.showOsd = false;
        luma::SyncEngine relEngine(cfg);
        relEngine.SetMonitors(MakeTestMonitors(80, 40, 60));
        auto relDown = relEngine.AdjustBrightnessByDelta(-5, 5000);
        CHECK(relDown.writes.size() == 3);
        CHECK(relDown.writes[0].targetBrightness == 75);
        CHECK(relDown.writes[1].targetBrightness == 35);
        CHECK(relDown.writes[2].targetBrightness == 55);
        CHECK(relDown.shouldShowOsd == false);
        CHECK(relDown.osdBrightness == 75);
    }

    // 3. TrayIcon window-class filter, hover hook interception, leave detection, and shutdown safety
    {
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"Progman"));
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"WorkerW"));
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"CabinetWClass"));
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"ExploreWClass"));
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"#32768"));
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"#32770"));
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"OperationStatusWindow"));
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"TaskListThumbnailWnd"));
        CHECK(luma::TrayIcon::IsNonTrayExplorerClass(L"MultitaskingViewFrame"));
        CHECK(!luma::TrayIcon::IsNonTrayExplorerClass(L"Shell_TrayWnd"));
        CHECK(!luma::TrayIcon::IsNonTrayExplorerClass(L"NotifyIconOverflowWindow"));
        CHECK(!luma::TrayIcon::IsNonTrayExplorerClass(L"TopLevelWindowForOverflowXamlIsland"));
        CHECK(!luma::TrayIcon::IsNonTrayExplorerClass(L"tooltips_class32"));

        HINSTANCE hInst = GetModuleHandleW(nullptr);
        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(wc);
        wc.lpfnWndProc = DefWindowProcW;
        wc.hInstance = hInst;
        wc.lpszClassName = L"LumaTray_TestTrayHost";
        RegisterClassExW(&wc);

        HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, hInst, nullptr);
        CHECK(hwnd != nullptr);

        std::vector<int> wheelDeltas;
        bool blockZone = false;
        int startupQueryCount = 0;
        luma::TrayIcon tray;
        luma::TrayIcon::Callbacks cb{};
        cb.onMouseWheel = [&](int delta) {
            wheelDeltas.push_back(delta);
        };
        cb.canInterceptWheelAt = [&](POINT pt) {
            return !(blockZone && pt.x == 115 && pt.y == 115);
        };
        cb.isStartupEnabled = [&]() {
            ++startupQueryCount;
            return false;
        };
        tray.Initialize(hInst, hwnd, std::move(cb));

        // WM_MOUSEMOVE over tray must NOT trigger expensive Task Scheduler / registry queries
        const auto cfg = luma::ConfigManager::CreateDefault();
        CHECK(tray.HandleTrayMessage(0, WM_MOUSEMOVE, cfg, false));
        CHECK(startupQueryCount == 0);
        CHECK(!tray.HandleRawInput(0));

        CHECK(!tray.IsHoverTracking());
        CHECK(!tray.ShouldInterceptWheelAt(POINT{10, 10}));
        CHECK(!tray.HandleTimer(9999));
        CHECK(tray.HandleTimer(luma::TrayIcon::kHoverCheckTimerId));

        tray.HandleWheelMessage(MAKEWPARAM(0, static_cast<WORD>(WHEEL_DELTA)));
        tray.HandleWheelMessage(MAKEWPARAM(0, static_cast<WORD>(static_cast<short>(-WHEEL_DELTA))));
        tray.HandleWheelMessage(MAKEWPARAM(0, static_cast<WORD>(40)));
        tray.HandleWheelMessage(MAKEWPARAM(0, static_cast<WORD>(80)));
        tray.SetWheelStep(10);
        tray.HandleWheelMessage(MAKEWPARAM(0, static_cast<WORD>(WHEEL_DELTA)));
        tray.HandleWheelMessage(MAKEWPARAM(0, static_cast<WORD>(WHEEL_DELTA)), 3);
        tray.SetWheelStep(5);
        CHECK(wheelDeltas.size() == 5);
        if (wheelDeltas.size() == 5) {
            CHECK(wheelDeltas[0] == 5);
            CHECK(wheelDeltas[1] == -5);
            CHECK(wheelDeltas[2] == 5);
            CHECK(wheelDeltas[3] == 10);
            CHECK(wheelDeltas[4] == 3);
        }

        wheelDeltas.clear();
        const RECT iconRect{100, 100, 132, 132};
        const bool hoverActivated = tray.ActivateHoverForTest(iconRect, false);
        CHECK(hoverActivated);
        if (hoverActivated) {
            CHECK(tray.IsHoverTracking());
            CHECK(tray.ShouldInterceptWheelAt(POINT{110, 110}));
            CHECK(!tray.ShouldInterceptWheelAt(POINT{132, 110})); // right edge exclusive
            CHECK(!tray.ShouldInterceptWheelAt(POINT{99, 110}));

            blockZone = true;
            CHECK(!tray.ShouldInterceptWheelAt(POINT{115, 115}));
            blockZone = false;

            MSLLHOOKSTRUCT msInside{};
            msInside.pt = POINT{110, 110};
            msInside.mouseData = MAKELONG(0, static_cast<WORD>(WHEEL_DELTA));
            CHECK(tray.HandleLowLevelMouseEvent(HC_ACTION, WM_MOUSEWHEEL, &msInside) == true);

            MSLLHOOKSTRUCT msOutside{};
            msOutside.pt = POINT{200, 200};
            msOutside.mouseData = MAKELONG(0, static_cast<WORD>(WHEEL_DELTA));
            CHECK(tray.HandleLowLevelMouseEvent(HC_ACTION, WM_MOUSEWHEEL, &msOutside) == false);

            // Pump posted WM_APP_TRAY_WHEEL
            MSG msg{};
            while (PeekMessageW(&msg, hwnd, 0, 0, PM_REMOVE)) {
                if (msg.message == luma::WM_APP_TRAY_WHEEL) {
                    tray.HandleWheelMessage(msg.wParam);
                }
            }
            CHECK(wheelDeltas.size() == 1);
            if (wheelDeltas.size() == 1) {
                CHECK(wheelDeltas[0] == 5);
            }

            // Moving mouse outside iconRect posts WM_APP_TRAY_HOVER_CHECK once
            CHECK(tray.HandleLowLevelMouseEvent(HC_ACTION, WM_MOUSEMOVE, &msOutside) == false);
            bool sawHoverCheck = false;
            while (PeekMessageW(&msg, hwnd, 0, 0, PM_REMOVE)) {
                if (msg.message == luma::WM_APP_TRAY_HOVER_CHECK) {
                    sawHoverCheck = true;
                    // Unless cursor happens to be inside (100,100)-(132,132), this stops tracking
                    POINT cur{};
                    if (GetCursorPos(&cur) && !PtInRect(&iconRect, cur)) {
                        tray.HandleHoverCheckMessage();
                    }
                }
            }
            CHECK(sawHoverCheck);
            POINT cur{};
            if (GetCursorPos(&cur) && !PtInRect(&iconRect, cur)) {
                CHECK(!tray.IsHoverTracking());
            }
        }

        tray.Shutdown();
        CHECK(!tray.IsHoverTracking());
        CHECK(!tray.HasHoverHook());
        CHECK(!tray.IsRawMouseSinkActive());
        // Post-shutdown safety: hwnd_ & callbacks_ cleared
        wheelDeltas.clear();
        CHECK(!tray.ActivateHoverForTest(iconRect, false));
        tray.HandleWheelMessage(MAKEWPARAM(0, static_cast<WORD>(WHEEL_DELTA)));
        CHECK(wheelDeltas.empty());

        // 4. Raw mouse fallback when foreground is higher integrity (e.g. Task Manager) or hook is unavailable
        wheelDeltas.clear();
        luma::TrayIcon rawTray;
        luma::TrayIcon::Callbacks rawCb{};
        rawCb.onMouseWheel = [&](int delta) {
            wheelDeltas.push_back(delta);
        };
        rawCb.canInterceptWheelAt = [&](POINT pt) {
            return !(blockZone && pt.x == 115 && pt.y == 115);
        };
        rawTray.Initialize(hInst, hwnd, std::move(rawCb));
        const bool fallbackHoverActivated = rawTray.ActivateHoverForTest(iconRect, false);
        CHECK(fallbackHoverActivated);
        if (fallbackHoverActivated) {
            CHECK(rawTray.HasHoverHook());
            RAWMOUSE rmUp{};
            rmUp.usButtonFlags = RI_MOUSE_WHEEL;
            rmUp.usButtonData = static_cast<USHORT>(static_cast<short>(WHEEL_DELTA));

            // When WH_MOUSE_LL is active and foreground is NOT higher integrity, WM_INPUT must NOT double-step
            CHECK(!rawTray.HandleRawMouseData(rmUp, POINT{110, 110}, false, false));
            CHECK(wheelDeltas.empty());

            // When foreground IS higher integrity (UIPI blocks WH_MOUSE_LL), raw mouse fallback handles it
            CHECK(rawTray.HandleRawMouseData(rmUp, POINT{110, 110}, true, false));
            CHECK(wheelDeltas.size() == 1);
            if (wheelDeltas.size() == 1) {
                CHECK(wheelDeltas[0] == 5);
            }

            RAWMOUSE rmDown{};
            rmDown.usButtonFlags = RI_MOUSE_WHEEL;
            rmDown.usButtonData = static_cast<USHORT>(static_cast<short>(-WHEEL_DELTA));
            CHECK(rawTray.HandleRawMouseData(rmDown, POINT{110, 110}, true, false));
            CHECK(wheelDeltas.size() == 2);
            if (wheelDeltas.size() == 2) {
                CHECK(wheelDeltas[1] == -5);
            }

            // Outside rect, blocked zone, non-wheel button, or zero delta are ignored
            CHECK(!rawTray.HandleRawMouseData(rmUp, POINT{200, 200}, true, false));
            blockZone = true;
            CHECK(!rawTray.HandleRawMouseData(rmUp, POINT{115, 115}, true, false));
            blockZone = false;

            RAWMOUSE rmBtn{};
            rmBtn.usButtonFlags = RI_MOUSE_LEFT_BUTTON_DOWN;
            CHECK(!rawTray.HandleRawMouseData(rmBtn, POINT{110, 110}, true, false));

            RAWMOUSE rmZero{};
            rmZero.usButtonFlags = RI_MOUSE_WHEEL;
            rmZero.usButtonData = 0;
            CHECK(!rawTray.HandleRawMouseData(rmZero, POINT{110, 110}, true, false));

            // When hoverHook_ is unavailable (disabled/failed), raw mouse fallback works even at same IL
            rawTray.DisableHoverHookForTest();
            CHECK(!rawTray.HasHoverHook());
            CHECK(rawTray.HandleRawMouseData(rmUp, POINT{110, 110}, false, false));
            CHECK(wheelDeltas.size() == 3);
            if (wheelDeltas.size() == 3) {
                CHECK(wheelDeltas[2] == 5);
            }
        }

        rawTray.Shutdown();
        CHECK(!rawTray.IsHoverTracking());
        CHECK(!rawTray.HasHoverHook());
        CHECK(!rawTray.IsRawMouseSinkActive());
        DestroyWindow(hwnd);
        UnregisterClassW(wc.lpszClassName, hInst);
    }

    // 5. Context menu modal loop reentrancy guard & Shutdown()/EndMenu() safety
    {
        HINSTANCE hInst = GetModuleHandleW(nullptr);
        struct MenuTestState {
            luma::TrayIcon tray;
            luma::AppConfig cfg = luma::ConfigManager::CreateDefault();
            int startupQueries = 0;
            int menuCommands = 0;
            bool timerFired = false;
            bool sawInContextMenu = false;
        } state;

        auto menuWndProc = [](HWND h, UINT msg, WPARAM wp, LPARAM lp) -> LRESULT {
            if (msg == WM_NCCREATE) {
                const auto* cs = reinterpret_cast<const CREATESTRUCTW*>(lp);
                SetWindowLongPtrW(h, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(cs->lpCreateParams));
                return TRUE;
            }
            auto* st = reinterpret_cast<MenuTestState*>(GetWindowLongPtrW(h, GWLP_USERDATA));
            if (st && msg == WM_TIMER && wp == 8888) {
                KillTimer(h, 8888);
                st->timerFired = true;
                st->sawInContextMenu = st->tray.IsInContextMenuForTest();
                // Reentrant WM_CONTEXTMENU while menu is open must be ignored without querying startup again
                st->tray.HandleTrayMessage(0, WM_CONTEXTMENU, st->cfg, false);
                // Shutdown inside modal TrackPopupMenuEx must call EndMenu() and clear callbacks
                st->tray.Shutdown();
                return 0;
            }
            return DefWindowProcW(h, msg, wp, lp);
        };

        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(wc);
        wc.lpfnWndProc = menuWndProc;
        wc.hInstance = hInst;
        wc.lpszClassName = L"LumaTray_TestMenuHost";
        RegisterClassExW(&wc);

        HWND menuHwnd = CreateWindowExW(WS_EX_TOOLWINDOW, wc.lpszClassName, L"", WS_POPUP,
                                        0, 0, 1, 1, nullptr, nullptr, hInst, &state);
        CHECK(menuHwnd != nullptr);

        luma::TrayIcon::Callbacks mcb{};
        mcb.isStartupEnabled = [&]() {
            ++state.startupQueries;
            return false;
        };
        mcb.onMenuCommand = [&](UINT) {
            ++state.menuCommands;
        };
        (void)state.tray.Initialize(hInst, menuHwnd, std::move(mcb));

        SetTimer(menuHwnd, 8888, 25, nullptr);
        state.tray.HandleTrayMessage(0, WM_CONTEXTMENU, state.cfg, false);
        KillTimer(menuHwnd, 8888);

        CHECK(!state.tray.IsInContextMenuForTest());
        CHECK(state.menuCommands == 0);
        if (state.timerFired) {
            CHECK(state.sawInContextMenu);
            CHECK(state.startupQueries == 1);
        }

        state.tray.Shutdown();
        DestroyWindow(menuHwnd);
        UnregisterClassW(wc.lpszClassName, hInst);
    }
}

void TestElevationUipiAndStartupHelpers() {
    const DWORD selfRid = luma::GetCurrentProcessIntegrityLevel();
    CHECK(selfRid >= SECURITY_MANDATORY_LOW_RID);

    // Exercise GetTokenIntegrityLevelWithBuffer heap-allocation & alignment fallback paths
    {
        CHECK(luma::detail::GetTokenIntegrityLevelWithBuffer(nullptr, nullptr, 0) == 0);
        HANDLE hToken = nullptr;
        CHECK(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &hToken) != FALSE);
        if (hToken) {
            alignas(TOKEN_MANDATORY_LABEL) uint8_t tooSmall[16]{};
            CHECK(luma::detail::GetTokenIntegrityLevelWithBuffer(hToken, tooSmall, sizeof(tooSmall)) == selfRid);
            CHECK(luma::detail::GetTokenIntegrityLevelWithBuffer(hToken, nullptr, 0) == selfRid);
            alignas(TOKEN_MANDATORY_LABEL) uint8_t unalignedStorage[257]{};
            CHECK(luma::detail::GetTokenIntegrityLevelWithBuffer(hToken, unalignedStorage + 1, 256) == selfRid);
            CloseHandle(hToken);
        }
    }

    // Exercise GetCurrentExecutablePathWithBuffer doubling heap-reallocation path
    {
        wchar_t fullStack[MAX_PATH]{};
        std::unique_ptr<wchar_t, luma::detail::FreeDeleter> fullHeap;
        const wchar_t* fullPath = luma::detail::GetCurrentExecutablePathWithBuffer(fullStack, MAX_PATH, fullHeap);
        CHECK(fullPath != nullptr && fullPath[0] != L'\0');
        const std::wstring expectedPath = fullPath ? fullPath : L"";

        wchar_t tinyStack[4]{};
        std::unique_ptr<wchar_t, luma::detail::FreeDeleter> tinyHeap;
        const wchar_t* grownPath = luma::detail::GetCurrentExecutablePathWithBuffer(tinyStack, 4, tinyHeap);
        CHECK(grownPath != nullptr);
        CHECK(tinyHeap != nullptr);
        if (grownPath) {
            CHECK(std::wstring(grownPath) == expectedPath);
        }

        // Reusing heap handle on a call that fits on stack must release prior heap buffer
        const wchar_t* stackAgain = luma::detail::GetCurrentExecutablePathWithBuffer(fullStack, MAX_PATH, tinyHeap);
        CHECK(stackAgain != nullptr);
        if (expectedPath.size() < MAX_PATH) {
            CHECK(tinyHeap == nullptr);
        }

        CHECK(luma::detail::GetCurrentExecutablePathWithBuffer(nullptr, 8, tinyHeap) == nullptr);
        CHECK(tinyHeap == nullptr);
        CHECK(luma::detail::GetCurrentExecutablePathWithBuffer(tinyStack, 0, tinyHeap) == nullptr);
        CHECK(tinyHeap == nullptr);
    }

    (void)luma::IsProcessElevated();
    (void)luma::IsForegroundWindowHigherIntegrity();

    CHECK(luma::IsHigherIntegrityRid(SECURITY_MANDATORY_HIGH_RID, SECURITY_MANDATORY_MEDIUM_RID));
    CHECK(!luma::IsHigherIntegrityRid(SECURITY_MANDATORY_MEDIUM_RID, SECURITY_MANDATORY_HIGH_RID));
    CHECK(!luma::IsHigherIntegrityRid(SECURITY_MANDATORY_MEDIUM_RID, SECURITY_MANDATORY_MEDIUM_RID));
    CHECK(!luma::IsHigherIntegrityRid(0, SECURITY_MANDATORY_MEDIUM_RID));
    CHECK(!luma::IsHigherIntegrityRid(SECURITY_MANDATORY_HIGH_RID, 0));

    HINSTANCE hInst = GetModuleHandleW(nullptr);
    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = DefWindowProcW;
    wc.hInstance = hInst;
    wc.lpszClassName = L"LumaTray_TestUipiHost";
    RegisterClassExW(&wc);

    HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, hInst, nullptr);
    CHECK(hwnd != nullptr);

    DWORD winRid = 0;
    bool denied = false;
    CHECK(luma::QueryWindowIntegrityLevel(hwnd, winRid, denied));
    CHECK(winRid == selfRid);
    CHECK(!denied);
    CHECK(!luma::QueryWindowIntegrityLevel(nullptr, winRid, denied));
    CHECK(!denied);

    const UINT dummyMsg = RegisterWindowMessageW(L"TaskbarCreated");
    CHECK(luma::AllowTrayMessagesAcrossUipi(hwnd, dummyMsg));
    CHECK(luma::AllowTrayMessagesAcrossUipi(hwnd, 0));
    CHECK(!luma::AllowTrayMessagesAcrossUipi(nullptr, dummyMsg));

    DestroyWindow(hwnd);
    UnregisterClassW(wc.lpszClassName, hInst);

    // Destroyed HWND must fail cleanly without reporting access denied
    CHECK(!luma::QueryWindowIntegrityLevel(hwnd, winRid, denied));
    CHECK(winRid == 0);
    CHECK(!denied);
    CHECK(!luma::AllowTrayMessagesAcrossUipi(hwnd, dummyMsg));

    // Single-instance mutex creation & duplicate detection
    const wchar_t* testMutex = L"Local\\LumaTray_UnitTest_Mutex_9F2A";
    bool exists1 = false, denied1 = false;
    HANDLE h1 = luma::CreateSingleInstanceMutex(testMutex, exists1, denied1);
    CHECK(h1 != nullptr);
    CHECK(!exists1);
    CHECK(!denied1);

    bool exists2 = false, denied2 = false;
    HANDLE h2 = luma::CreateSingleInstanceMutex(testMutex, exists2, denied2);
    CHECK(h2 != nullptr);
    CHECK(exists2);
    CHECK(!denied2);

    if (h2) CloseHandle(h2);
    if (h1) {
        ReleaseMutex(h1);
        CloseHandle(h1);
    }

    bool existsEmpty = false, deniedEmpty = false;
    CHECK(luma::CreateSingleInstanceMutex(L"", existsEmpty, deniedEmpty) == nullptr);
    CHECK(luma::CreateSingleInstanceMutex(nullptr, existsEmpty, deniedEmpty) == nullptr);

    // Registry startup helper roundtrip on an isolated test value name
    const wchar_t* testRunVal = L"LumaTray_UnitTest_Startup_Temp";
    CHECK(luma::StartupManager::SetRegistryStartupEnabled(false, testRunVal));
    CHECK(!luma::StartupManager::IsRegistryStartupEnabled(testRunVal));
    CHECK(luma::StartupManager::SetRegistryStartupEnabled(true, testRunVal));
    CHECK(luma::StartupManager::IsRegistryStartupEnabled(testRunVal));
    CHECK(luma::StartupManager::SetRegistryStartupEnabled(false, testRunVal));
    CHECK(!luma::StartupManager::IsRegistryStartupEnabled(testRunVal));

    CHECK(!luma::StartupManager::IsRegistryStartupEnabled(L""));
    CHECK(!luma::StartupManager::SetRegistryStartupEnabled(true, L""));
    CHECK(!luma::StartupManager::IsScheduledTaskEnabled(L""));
    CHECK(!luma::StartupManager::IsScheduledTaskEnabled(L"LumaTray_UnitTest_NonExistent_9F2A"));
    CHECK(!luma::StartupManager::SetScheduledTaskEnabled(true, L""));

    // StartupManager path validation
    CHECK(luma::StartupManager::MatchesExecutablePath(
        L"\"C:\\Program Files\\LumaTray\\luma-tray.exe\"",
        L"c:\\program files\\lumatray\\luma-tray.exe"));
    CHECK(luma::StartupManager::MatchesExecutablePath(
        L"\"C:\\Program Files\\LumaTray\\luma-tray.exe\" --minimized",
        L"C:\\Program Files\\LumaTray\\luma-tray.exe"));
    CHECK(luma::StartupManager::MatchesExecutablePath(
        L"C:\\Program Files\\LumaTray\\luma-tray.exe",
        L"C:\\Program Files\\LumaTray\\luma-tray.exe"));
    CHECK(luma::StartupManager::MatchesExecutablePath(
        L"C:\\LumaTray\\luma-tray.exe --arg",
        L"C:\\LumaTray\\luma-tray.exe"));
    CHECK(!luma::StartupManager::MatchesExecutablePath(
        L"\"C:\\OtherFolder\\luma-tray.exe\"",
        L"C:\\Program Files\\LumaTray\\luma-tray.exe"));
    CHECK(!luma::StartupManager::MatchesExecutablePath(
        L"\"C:\\Program Files\\LumaTray\\luma-tray.exe",
        L"C:\\Program Files\\LumaTray\\luma-tray.exe"));
    CHECK(!luma::StartupManager::MatchesExecutablePath(L"", L"C:\\luma-tray.exe"));
}

void TestMouseChordProcessorAndExcludedProcesses() {
    using luma::ChordButtonState;
    using luma::MouseButtonTrigger;
    using luma::MouseChordEventType;
    using luma::MouseChordInput;
    using luma::MouseChordProcessor;
    using luma::MouseChordTarget;

    const auto defaultBindings = luma::ConfigManager::CreateDefault().mouseShortcuts;

    // 1. Single tap X1 & X2 -> pass-through (never swallowed, never replayed) while tracking hold state
    {
        MouseChordProcessor proc;
        proc.SetBindings(defaultBindings);
        auto d1 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 1000, 0});
        CHECK(!d1.swallow);
        CHECK(d1.replayTap == MouseButtonTrigger::None);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Pending);
        CHECK(proc.HasActiveHold());

        auto u1 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 1050, 0});
        CHECK(!u1.swallow);
        CHECK(u1.replayTap == MouseButtonTrigger::None);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Idle);
        CHECK(!proc.HasActiveHold());

        // Injected passthrough must never be swallowed or alter state
        auto injDown = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 1060, MouseChordProcessor::kInjectedExtraInfo});
        auto injUp = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 1061, MouseChordProcessor::kInjectedExtraInfo});
        CHECK(!injDown.swallow);
        CHECK(injDown.replayTap == MouseButtonTrigger::None);
        CHECK(!injUp.swallow);
        CHECK(!proc.HasActiveHold());

        // Single tap X2
        auto d2 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 1100, 0});
        CHECK(!d2.swallow);
        CHECK(d2.replayTap == MouseButtonTrigger::None);
        auto u2 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 1120, 0});
        CHECK(!u2.swallow);
        CHECK(u2.replayTap == MouseButtonTrigger::None);
    }

    // 2. Hold + Wheel -> ChordActive, wheel swallowed & routed, generation increments per hold, button down/up pass through
    {
        MouseChordProcessor proc;
        proc.SetBindings(defaultBindings);
        auto d1 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 2000, 0});
        CHECK(!d1.swallow);
        const uint32_t gen1 = proc.GetChordGeneration(MouseButtonTrigger::XButton1);
        CHECK(gen1 > 0);

        auto w1 = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 2020, 0});
        CHECK(w1.swallow == true);
        CHECK(w1.wheelTarget == MouseChordTarget::Brightness);
        CHECK(w1.wheelDelta == WHEEL_DELTA);
        CHECK(w1.chordGeneration == gen1);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::ChordActive);

        auto u1 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 2080, 0});
        CHECK(!u1.swallow);
        CHECK(u1.replayTap == MouseButtonTrigger::None);
        CHECK(!proc.HasActiveHold());

        // Second hold gets a new generation so smooth-wheel accumulator resets cleanly
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 2200, 0});
        const uint32_t gen2 = proc.GetChordGeneration(MouseButtonTrigger::XButton1);
        CHECK(gen2 > gen1);
        auto w2 = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, -40, 2210, 0});
        CHECK(w2.swallow == true);
        CHECK(w2.wheelTarget == MouseChordTarget::Brightness);
        CHECK(w2.wheelDelta == -40);
        CHECK(w2.chordGeneration == gen2);
        proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 2250, 0});

        // X2 controls Volume
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 2300, 0});
        auto wVol = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 2310, 0});
        CHECK(wVol.swallow == true);
        CHECK(wVol.wheelTarget == MouseChordTarget::Volume);
        auto u2 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 2350, 0});
        CHECK(!u2.swallow);
        CHECK(u2.replayTap == MouseButtonTrigger::None);

        // Plain wheel when idle passes through
        auto wIdle = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 2400, 0});
        CHECK(!wIdle.swallow);
        CHECK(wIdle.wheelTarget == MouseChordTarget::None);
    }

    // 3. Simultaneous X1 + X2 hold: most recently pressed controls wheel, releasing passes through cleanly
    {
        MouseChordProcessor proc;
        proc.SetBindings(defaultBindings);
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 3000, 0});
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 3010, 0});
        auto wBoth = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 3020, 0});
        CHECK(wBoth.swallow == true);
        CHECK(wBoth.wheelTarget == MouseChordTarget::Volume);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::ChordActive);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton2) == ChordButtonState::ChordActive);

        auto u2 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 3040, 0});
        CHECK(!u2.swallow);
        CHECK(u2.replayTap == MouseButtonTrigger::None);

        // X1 is still held -> subsequent scroll switches cleanly back to Brightness
        auto wX1 = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, -WHEEL_DELTA, 3060, 0});
        CHECK(wX1.swallow == true);
        CHECK(wX1.wheelTarget == MouseChordTarget::Brightness);

        auto u1 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 3080, 0});
        CHECK(!u1.swallow);
        CHECK(u1.replayTap == MouseButtonTrigger::None);

        // X1 ChordActive, then X2 pressed and released WITHOUT scrolling -> X2 passes through while X1 stays ChordActive
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 3100, 0});
        proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 3110, 0});
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 3120, 0});
        auto u2Tap = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 3130, 0});
        CHECK(!u2Tap.swallow);
        CHECK(u2Tap.replayTap == MouseButtonTrigger::None);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::ChordActive);
        proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 3140, 0});
    }

    // 4. Mid-hold bypass (switching to excluded app) resets cleanly
    {
        MouseChordProcessor proc;
        proc.SetBindings(defaultBindings);
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 4000, 0});
        CHECK(proc.HasActiveHold());

        proc.SetBypassed(true);
        CHECK(!proc.HasActiveHold());
        CHECK(proc.IsBypassed());

        auto upBypassed = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 4020, 0});
        CHECK(!upBypassed.swallow);
        CHECK(upBypassed.replayTap == MouseButtonTrigger::None);

        auto downBypassed = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 4030, 0});
        CHECK(!downBypassed.swallow);
        auto wheelBypassed = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 4040, 0});
        CHECK(!wheelBypassed.swallow);

        proc.SetBypassed(false);
        CHECK(!proc.IsBypassed());
    }

    // 5. 10s safety timeout (boundary 9999 vs 10000 ms, staggered X1/X2)
    {
        MouseChordProcessor proc;
        proc.SetBindings(defaultBindings);
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 1000, 0});
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 5000, 0});
        CHECK(!proc.CheckTimeout(10999));
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Pending);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton2) == ChordButtonState::Pending);

        CHECK(proc.CheckTimeout(11000));
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Idle);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton2) == ChordButtonState::Pending);

        // Timed-out X1 release passes through without replaying a late Back click
        auto lateUp = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 11050, 0});
        CHECK(!lateUp.swallow);
        CHECK(lateUp.replayTap == MouseButtonTrigger::None);

        CHECK(!proc.CheckTimeout(14999));
        CHECK(proc.CheckTimeout(15000));
        CHECK(!proc.HasActiveHold());

        // Active wheel scrolling refreshes the 10s inactivity watchdog
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 20000, 0});
        proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 26000, 0});
        CHECK(!proc.CheckTimeout(30000)); // 10s since press, only 4s since last wheel
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::ChordActive);
        CHECK(!proc.CheckTimeout(35999));
        CHECK(proc.CheckTimeout(36000));  // 10s since last wheel event
        CHECK(!proc.HasActiveHold());
    }

    // 6. Custom & swapped arbitrary bindings: Mouse4->Volume, Mouse5->Brightness, Middle, Right, stepOverride, invert, modifiers
    {
        MouseChordProcessor proc;
        proc.SetBindings({
            {MouseButtonTrigger::XButton1, luma::MouseMod_None, MouseChordTarget::Volume, 8, true},
            {MouseButtonTrigger::XButton2, luma::MouseMod_None, MouseChordTarget::Brightness, 15, false},
            {MouseButtonTrigger::Middle,   luma::MouseMod_None, MouseChordTarget::Volume, 3, false},
            {MouseButtonTrigger::Right,    luma::MouseMod_None, MouseChordTarget::Brightness, 1, true},
        });

        // X1 now controls Volume with step 8 and inverted wheel
        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 1000, 0});
        auto wSwap1 = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 1010, 0});
        CHECK(wSwap1.swallow);
        CHECK(wSwap1.wheelTarget == MouseChordTarget::Volume);
        CHECK(wSwap1.stepOverride == 8);
        CHECK(wSwap1.wheelDelta == -WHEEL_DELTA);
        proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 1020, 0});

        // Middle button passes through and chord-scrolls cleanly
        auto md = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::Middle, 0, 2000, 0});
        CHECK(!md.swallow);
        CHECK(proc.GetButtonState(MouseButtonTrigger::Middle) == ChordButtonState::Pending);
        auto mu = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::Middle, 0, 2020, 0});
        CHECK(!mu.swallow);
        CHECK(mu.replayTap == MouseButtonTrigger::None);
        CHECK(proc.GetButtonState(MouseButtonTrigger::Middle) == ChordButtonState::Idle);

        proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::Middle, 0, 2100, 0});
        auto mw = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 2110, 0});
        CHECK(mw.swallow);
        CHECK(mw.wheelTarget == MouseChordTarget::Volume);
        CHECK(mw.stepOverride == 3);
        auto muChord = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::Middle, 0, 2120, 0});
        CHECK(!muChord.swallow);
        CHECK(muChord.replayTap == MouseButtonTrigger::None);

        // Right button passes through and chord-scrolls with timeout safety
        auto rd = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::Right, 0, 3000, 0});
        CHECK(!rd.swallow);
        CHECK(proc.GetButtonState(MouseButtonTrigger::Right) == ChordButtonState::Pending);
        auto rw = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 3010, 0});
        CHECK(rw.swallow);
        CHECK(rw.wheelTarget == MouseChordTarget::Brightness);
        CHECK(rw.stepOverride == 1);
        CHECK(rw.wheelDelta == -WHEEL_DELTA);
        CHECK(proc.CheckTimeout(13010));
        CHECK(!proc.HasActiveHold());

        // Modifier-only chord (Ctrl + Wheel) & modifier + button specificity (Ctrl + Mouse4)
        MouseChordProcessor modProc;
        modProc.SetBindings({
            {MouseButtonTrigger::None,     luma::MouseMod_Ctrl, MouseChordTarget::Volume, 4, false},
            {MouseButtonTrigger::XButton1, luma::MouseMod_Ctrl, MouseChordTarget::Brightness, 10, false},
        });
        CHECK(modProc.UsesModifiers());

        // Bare Mouse4 passes through without entering Pending when only Ctrl+Mouse4 is bound
        auto bareX1 = modProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 4000, 0, luma::MouseMod_None});
        CHECK(!bareX1.swallow);
        CHECK(!modProc.HasActiveHold());

        // Ctrl+Wheel triggers Volume
        auto ctrlWheel = modProc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 4010, 0, luma::MouseMod_Ctrl});
        CHECK(ctrlWheel.swallow);
        CHECK(ctrlWheel.wheelTarget == MouseChordTarget::Volume);
        CHECK(ctrlWheel.stepOverride == 4);

        // Ctrl+Alt+Wheel does NOT hijack Ctrl+Wheel (exact match required for modifier-only)
        auto ctrlAltWheel = modProc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 4020, 0, luma::MouseMod_Ctrl | luma::MouseMod_Alt});
        CHECK(!ctrlAltWheel.swallow);

        // Ctrl+Mouse4+Wheel triggers Brightness with step 10 (ButtonDown passes through)
        auto ctrlX1Down = modProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 4030, 0, luma::MouseMod_Ctrl});
        CHECK(!ctrlX1Down.swallow);
        CHECK(modProc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Pending);
        auto ctrlX1Wheel = modProc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 4040, 0, luma::MouseMod_Ctrl});
        CHECK(ctrlX1Wheel.swallow);
        CHECK(ctrlX1Wheel.wheelTarget == MouseChordTarget::Brightness);
        CHECK(ctrlX1Wheel.stepOverride == 10);
        modProc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 4050, 0, luma::MouseMod_Ctrl});

        // Empty bindings disable all swallowing
        modProc.SetBindings({});
        CHECK(!modProc.HasAnyBinding());
        CHECK(!modProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 5000, 0, luma::MouseMod_Ctrl}).swallow);
        CHECK(!modProc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 5010, 0, luma::MouseMod_Ctrl}).swallow);
    }

    // 7. UI binding manipulation helpers (AssignTargetButton auto-swap, SwapTargetBindings, ToggleTargetInvert, SetTargetStep)
    {
        auto cfg = luma::ConfigManager::CreateDefault();

        // Assign Volume -> Mouse 4 when Brightness=Mouse 4, Volume=Mouse 5 -> swaps cleanly!
        luma::AssignTargetButton(cfg.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::XButton1);
        const auto* bBright = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        const auto* bVol = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Volume);
        CHECK(bBright != nullptr && bBright->button == MouseButtonTrigger::XButton2);
        CHECK(bVol != nullptr && bVol->button == MouseButtonTrigger::XButton1);

        // SwapTargetBindings swaps them back
        luma::SwapTargetBindings(cfg.mouseShortcuts);
        bBright = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        bVol = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Volume);
        CHECK(bBright != nullptr && bBright->button == MouseButtonTrigger::XButton1);
        CHECK(bVol != nullptr && bVol->button == MouseButtonTrigger::XButton2);

        // Disable Brightness, then assign Brightness -> Mouse 5 (steals from Volume)
        luma::AssignTargetButton(cfg.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::None);
        CHECK(luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness) == nullptr);
        luma::AssignTargetButton(cfg.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::XButton2);
        bBright = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        CHECK(bBright != nullptr && bBright->button == MouseButtonTrigger::XButton2);
        CHECK(luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Volume) == nullptr);

        // Toggle invert & SetTargetStep clamping + clearing stepOverride
        luma::ToggleTargetInvert(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        bBright = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        CHECK(bBright != nullptr && bBright->invert == true);

        cfg.mouseShortcuts[0].stepOverride = 12;
        CHECK(luma::GetEffectiveTargetStep(cfg, MouseChordTarget::Brightness) == 12);
        luma::SetTargetStep(cfg, MouseChordTarget::Brightness, 80); // clamps to 50 and clears primary stepOverride
        CHECK(cfg.mouseBrightnessStep == 50);
        CHECK(luma::GetEffectiveTargetStep(cfg, MouseChordTarget::Brightness) == 50);
        luma::SetTargetStep(cfg, MouseChordTarget::Volume, 0); // clamps to 1
        CHECK(cfg.mouseVolumeStep == 1);
        CHECK(luma::GetEffectiveTargetStep(cfg, MouseChordTarget::Volume) == 1);

        // Secondary binding stepOverride is preserved when SetTargetStep updates global + primary
        cfg.mouseShortcuts = {
            {MouseButtonTrigger::XButton1, luma::MouseMod_None, MouseChordTarget::Brightness, 12, true},
            {MouseButtonTrigger::None, luma::MouseMod_Ctrl, MouseChordTarget::Brightness, 3, false},
            {MouseButtonTrigger::XButton2, luma::MouseMod_Ctrl, MouseChordTarget::Volume, 4, false},
        };
        luma::SetTargetStep(cfg, MouseChordTarget::Brightness, 10);
        CHECK(cfg.mouseBrightnessStep == 10);
        CHECK(cfg.mouseShortcuts[0].stepOverride == 0);
        CHECK(cfg.mouseShortcuts[1].stepOverride == 3); // secondary binding preserved!

        // AssignTargetButton preserves stepOverride/invert & swaps with modifier binding instead of wiping Brightness
        luma::AssignTargetButton(cfg.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::XButton1);
        CHECK(cfg.mouseShortcuts.size() == 3);
        const auto* bPrimaryBright = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        const auto* bPrimaryVol = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Volume);
        CHECK(bPrimaryVol != nullptr && bPrimaryVol->button == MouseButtonTrigger::XButton1 &&
              bPrimaryVol->modifiers == luma::MouseMod_None && bPrimaryVol->stepOverride == 4);
        CHECK(bPrimaryBright != nullptr && bPrimaryBright->button == MouseButtonTrigger::XButton2 &&
              bPrimaryBright->modifiers == luma::MouseMod_Ctrl && bPrimaryBright->invert == true);

        // ToggleTargetModifier & SetTargetButtonKeepModifiers workflows
        cfg.mouseShortcuts.clear();
        luma::ToggleTargetModifier(cfg.mouseShortcuts, MouseChordTarget::Brightness, luma::MouseMod_Ctrl);
        bBright = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        CHECK(bBright != nullptr && bBright->button == MouseButtonTrigger::None && bBright->modifiers == luma::MouseMod_Ctrl);

        luma::SetTargetButtonKeepModifiers(cfg.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::XButton1);
        bBright = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        CHECK(bBright != nullptr && bBright->button == MouseButtonTrigger::XButton1 && bBright->modifiers == luma::MouseMod_Ctrl);

        luma::SetTargetButtonKeepModifiers(cfg.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::None);
        bBright = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
        CHECK(bBright != nullptr && bBright->button == MouseButtonTrigger::None && bBright->modifiers == luma::MouseMod_Ctrl);

        luma::ToggleTargetModifier(cfg.mouseShortcuts, MouseChordTarget::Brightness, luma::MouseMod_Ctrl);
        CHECK(luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness) == nullptr);

        // Wheel Only on disabled target defaults to Ctrl + Wheel
        luma::SetTargetButtonKeepModifiers(cfg.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::None);
        bVol = luma::FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Volume);
        CHECK(bVol != nullptr && bVol->button == MouseButtonTrigger::None && bVol->modifiers == luma::MouseMod_Ctrl);

        // Bit-packing roundtrip for WM_APP_MOUSE_CHORD_WHEEL (target, stepOverride, signed wheelDelta, generation)
        {
            const WORD packedTargetStep = MAKEWORD(static_cast<uint8_t>(MouseChordTarget::Volume), static_cast<uint8_t>(17));
            const WPARAM wp = MAKEWPARAM(packedTargetStep, static_cast<WORD>(static_cast<short>(-WHEEL_DELTA)));
            const LPARAM lp = static_cast<LPARAM>(42u);
            const WORD unpackedTargetStep = LOWORD(wp);
            CHECK(static_cast<MouseChordTarget>(LOBYTE(unpackedTargetStep)) == MouseChordTarget::Volume);
            CHECK(static_cast<int>(HIBYTE(unpackedTargetStep)) == 17);
            CHECK(static_cast<short>(HIWORD(wp)) == -WHEEL_DELTA);
            CHECK(static_cast<uint32_t>(lp) == 42u);
        }

        CHECK(luma::FormatMouseTriggerDisplay({MouseButtonTrigger::XButton1, luma::MouseMod_None, MouseChordTarget::Brightness}) == L"Mouse 4");
        CHECK(luma::FormatMouseTriggerDisplay({MouseButtonTrigger::None, luma::MouseMod_Ctrl | luma::MouseMod_Shift, MouseChordTarget::Volume}) == L"Ctrl + Shift + Wheel");
    }

    // 8. Excluded process path matching
    {
        const std::vector<std::wstring> excluded = {L"discord.exe", L"C:\\Games\\cs2.exe"};
        CHECK(luma::IsProcessPathExcluded(L"C:\\Users\\Test\\AppData\\Local\\Discord\\app-1.0\\Discord.exe", excluded));
        CHECK(luma::IsProcessPathExcluded(L"c:\\games\\cs2.exe", excluded));
        CHECK(!luma::IsProcessPathExcluded(L"C:\\Other\\cs2.exe", excluded));
        CHECK(!luma::IsProcessPathExcluded(L"C:\\Windows\\System32\\cs.exe", excluded));
        CHECK(!luma::IsProcessPathExcluded(L"C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe", excluded));
        CHECK(!luma::IsProcessPathExcluded(L"", excluded));
        CHECK(!luma::IsProcessPathExcluded(L"C:\\Discord.exe", {}));
    }

    // 9. Deferred-Tap mode for XButton1/XButton2 (desktop) & pass-through for Middle/Right/Games
    {
        MouseChordProcessor proc;
        proc.SetBindings(defaultBindings);
        proc.SetDeferredTapEnabled(true);
        CHECK(proc.IsDeferredTapEnabled());
        CHECK(MouseChordProcessor::IsDeferrableButton(MouseButtonTrigger::XButton1));
        CHECK(MouseChordProcessor::IsDeferrableButton(MouseButtonTrigger::XButton2));
        CHECK(!MouseChordProcessor::IsDeferrableButton(MouseButtonTrigger::Middle));
        CHECK(!MouseChordProcessor::IsDeferrableButton(MouseButtonTrigger::Right));

        // 9a. Tap X1 without scrolling -> swallow DOWN, swallow UP, replay X1 immediately on UP
        auto d1 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 1000, 0});
        CHECK(d1.swallow);
        CHECK(d1.replayTap == MouseButtonTrigger::None);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Pending);

        // Injected replay events (kInjectedExtraInfo) must pass straight through cleanly
        auto injDown = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 1010, MouseChordProcessor::kInjectedExtraInfo});
        auto injUp = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 1011, MouseChordProcessor::kInjectedExtraInfo});
        CHECK(!injDown.swallow);
        CHECK(injDown.replayTap == MouseButtonTrigger::None);
        CHECK(!injUp.swallow);
        CHECK(injUp.replayTap == MouseButtonTrigger::None);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Pending);

        auto u1 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 1050, 0});
        CHECK(u1.swallow);
        CHECK(u1.replayTap == MouseButtonTrigger::XButton1);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Idle);
        CHECK(!proc.HasActiveHold());

        // 9b. Tap X2 without scrolling -> swallow DOWN, swallow UP, replay X2 immediately on UP
        auto d2 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 1100, 0});
        CHECK(d2.swallow);
        auto u2 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 1130, 0});
        CHECK(u2.swallow);
        CHECK(u2.replayTap == MouseButtonTrigger::XButton2);
        CHECK(!proc.HasActiveHold());

        // 9c. Hold X1 + Wheel + release X1 -> swallow DOWN, WHEEL, UP, NO replayTap (no Back navigation)
        auto dc1 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 2000, 0});
        CHECK(dc1.swallow);
        auto wc1 = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 2020, 0});
        CHECK(wc1.swallow);
        CHECK(wc1.wheelTarget == MouseChordTarget::Brightness);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::ChordActive);
        auto uc1 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 2080, 0});
        CHECK(uc1.swallow);
        CHECK(uc1.replayTap == MouseButtonTrigger::None);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Idle);

        // Hold X2 + Wheel + release X2 -> swallow DOWN, WHEEL, UP, NO replayTap (no Forward navigation)
        auto dc2 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 2100, 0});
        CHECK(dc2.swallow);
        auto wc2 = proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, -WHEEL_DELTA, 2120, 0});
        CHECK(wc2.swallow);
        CHECK(wc2.wheelTarget == MouseChordTarget::Volume);
        auto uc2 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 2160, 0});
        CHECK(uc2.swallow);
        CHECK(uc2.replayTap == MouseButtonTrigger::None);

        // 9d. Middle & Right stay 0ms Pass-Through even when DeferredTapEnabled is true
        MouseChordProcessor mrProc;
        mrProc.SetBindings({
            {MouseButtonTrigger::Middle, luma::MouseMod_None, MouseChordTarget::Brightness, 0, false},
            {MouseButtonTrigger::Right,  luma::MouseMod_None, MouseChordTarget::Volume, 0, false},
        });
        mrProc.SetDeferredTapEnabled(true);
        auto md = mrProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::Middle, 0, 3000, 0});
        CHECK(!md.swallow);
        auto mu = mrProc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::Middle, 0, 3020, 0});
        CHECK(!mu.swallow);
        CHECK(mu.replayTap == MouseButtonTrigger::None);

        auto rd = mrProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::Right, 0, 3100, 0});
        CHECK(!rd.swallow);
        auto rw = mrProc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 3110, 0});
        CHECK(rw.swallow);
        CHECK(rw.wheelTarget == MouseChordTarget::Volume);
        auto ru = mrProc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::Right, 0, 3130, 0});
        CHECK(!ru.swallow);
        CHECK(ru.replayTap == MouseButtonTrigger::None);

        // 9e. 10s safety timeout in Deferred-Tap mode resets hold state while preserving swallowedDown
        // so the orphaned ButtonUp is swallowed without replaying a late tap or leaking WM_XBUTTONUP
        auto dt = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 4000, 0});
        CHECK(dt.swallow);
        CHECK(proc.CheckTimeout(14000));
        CHECK(!proc.HasActiveHold());
        CHECK(proc.HasSwallowedDown(MouseButtonTrigger::XButton1));
        auto ut = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 14050, 0});
        CHECK(ut.swallow);
        CHECK(ut.replayTap == MouseButtonTrigger::None);
        CHECK(!proc.HasSwallowedDown(MouseButtonTrigger::XButton1));
        // Any further ButtonUp passes through cleanly
        auto ut2 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 14080, 0});
        CHECK(!ut2.swallow);
        CHECK(ut2.replayTap == MouseButtonTrigger::None);

        // Reset(true) preserves swallowedDown (e.g. power suspend/resume); Reset(false) clears it
        CHECK(proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 4200, 0}).swallow);
        proc.Reset(true);
        CHECK(!proc.HasActiveHold());
        CHECK(proc.HasSwallowedDown(MouseButtonTrigger::XButton2));
        auto uReset = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 4250, 0});
        CHECK(uReset.swallow);
        CHECK(uReset.replayTap == MouseButtonTrigger::None);
        CHECK(!proc.HasSwallowedDown(MouseButtonTrigger::XButton2));

        // Missed ButtonUp after timeout + new ButtonDown that does NOT match bindings clears stale swallowedDown
        {
            MouseChordProcessor modTimeoutProc;
            modTimeoutProc.SetBindings({
                {MouseButtonTrigger::XButton1, luma::MouseMod_Ctrl, MouseChordTarget::Brightness, 5, false},
            });
            modTimeoutProc.SetDeferredTapEnabled(true);
            CHECK(modTimeoutProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 1000, 0, luma::MouseMod_Ctrl}).swallow);
            CHECK(modTimeoutProc.CheckTimeout(11000));
            CHECK(modTimeoutProc.HasSwallowedDown(MouseButtonTrigger::XButton1));
            // Suppose ButtonUp was lost; next press is bare X1 (no matching binding) -> must clear stale swallowedDown!
            auto bareNextDown = modTimeoutProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 12000, 0, luma::MouseMod_None});
            CHECK(!bareNextDown.swallow);
            CHECK(!modTimeoutProc.HasSwallowedDown(MouseButtonTrigger::XButton1));
            auto bareNextUp = modTimeoutProc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 12050, 0, luma::MouseMod_None});
            CHECK(!bareNextUp.swallow);
        }

        // 9f. Mid-hold mode switch (true -> false) finishes held button consistently by swallowedDown
        proc.SetDeferredTapEnabled(true);
        auto dSwitch1 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 5000, 0});
        CHECK(dSwitch1.swallow);
        proc.SetDeferredTapEnabled(false); // e.g., game entered fullscreen while X1 held
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Pending);
        auto uSwitch1 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 5030, 0});
        CHECK(uSwitch1.swallow);
        CHECK(uSwitch1.replayTap == MouseButtonTrigger::XButton1);
        // Next press uses new pass-through mode
        auto dSwitch2 = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 5100, 0});
        CHECK(!dSwitch2.swallow);
        proc.SetDeferredTapEnabled(true); // mode switches back to defer while X1 held in pass-through
        auto uSwitch2 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 5130, 0});
        CHECK(!uSwitch2.swallow);
        CHECK(uSwitch2.replayTap == MouseButtonTrigger::None);

        // 9g. Simultaneous X1 + X2 in Deferred-Tap mode
        proc.SetDeferredTapEnabled(true);
        CHECK(proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 6000, 0}).swallow);
        CHECK(proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 6010, 0}).swallow);
        CHECK(proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 6020, 0}).swallow);
        // Release X2 without scrolling after X2 press -> X2 replays tap, X1 remains ChordActive
        auto uX2Tap = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 6030, 0});
        CHECK(uX2Tap.swallow);
        CHECK(uX2Tap.replayTap == MouseButtonTrigger::XButton2);
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::ChordActive);
        auto uX1Done = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 6040, 0});
        CHECK(uX1Done.swallow);
        CHECK(uX1Done.replayTap == MouseButtonTrigger::None);

        // Both X1 & X2 pressed then scrolled -> both become ChordActive, neither replays on release
        CHECK(proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 6100, 0}).swallow);
        CHECK(proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 6110, 0}).swallow);
        CHECK(proc.ProcessEvent({MouseChordEventType::MouseWheel, MouseButtonTrigger::None, WHEEL_DELTA, 6120, 0}).swallow);
        auto uBoth2 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 6130, 0});
        CHECK(uBoth2.swallow);
        CHECK(uBoth2.replayTap == MouseButtonTrigger::None);
        auto uBoth1 = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 6140, 0});
        CHECK(uBoth1.swallow);
        CHECK(uBoth1.replayTap == MouseButtonTrigger::None);

        // 9h. Modifier + Mouse4 (Ctrl + X1): bare X1 passes through, Ctrl+X1 defers, repeated ButtonDown preserves state
        MouseChordProcessor modDeferProc;
        modDeferProc.SetBindings({
            {MouseButtonTrigger::XButton1, luma::MouseMod_Ctrl, MouseChordTarget::Brightness, 5, false},
        });
        modDeferProc.SetDeferredTapEnabled(true);
        auto bareDown = modDeferProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 7000, 0, luma::MouseMod_None});
        CHECK(!bareDown.swallow);
        CHECK(!modDeferProc.HasActiveHold());

        auto modDown = modDeferProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 7100, 0, luma::MouseMod_Ctrl});
        CHECK(modDown.swallow);
        // Repeated ButtonDown even after Ctrl released stays Pending & swallowed
        auto modRepeat = modDeferProc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 7110, 0, luma::MouseMod_None});
        CHECK(modRepeat.swallow);
        CHECK(modDeferProc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Pending);
        auto modUp = modDeferProc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 7120, 0, luma::MouseMod_None});
        CHECK(modUp.swallow);
        CHECK(modUp.replayTap == MouseButtonTrigger::XButton1);

        // 9i. Switching to excluded process (SetBypassed(true)) or clearing bindings mid-hold while swallowedDown==true
        // must swallow the orphaned ButtonUp without leaking an unpaired WM_XBUTTONUP or replaying a tap.
        proc.SetDeferredTapEnabled(true);
        proc.SetBypassed(false);
        auto dBypassMid = proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 8000, 0});
        CHECK(dBypassMid.swallow);
        CHECK(proc.HasSwallowedDown(MouseButtonTrigger::XButton1));
        proc.SetBypassed(true);
        CHECK(!proc.HasActiveHold());
        CHECK(proc.GetButtonState(MouseButtonTrigger::XButton1) == ChordButtonState::Idle);
        CHECK(proc.HasSwallowedDown(MouseButtonTrigger::XButton1));
        auto uOrphanBypass = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 8030, 0});
        CHECK(uOrphanBypass.swallow);
        CHECK(uOrphanBypass.replayTap == MouseButtonTrigger::None);
        CHECK(!proc.HasSwallowedDown(MouseButtonTrigger::XButton1));
        // Next press/release while bypassed passes straight through
        CHECK(!proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton1, 0, 8040, 0}).swallow);
        CHECK(!proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton1, 0, 8050, 0}).swallow);
        proc.SetBypassed(false);

        // Clearing bindings mid-hold also swallows orphaned ButtonUp cleanly without replay
        CHECK(proc.ProcessEvent({MouseChordEventType::ButtonDown, MouseButtonTrigger::XButton2, 0, 8100, 0}).swallow);
        proc.SetBindings({});
        CHECK(!proc.HasActiveHold());
        CHECK(proc.HasSwallowedDown(MouseButtonTrigger::XButton2));
        auto uOrphanClear = proc.ProcessEvent({MouseChordEventType::ButtonUp, MouseButtonTrigger::XButton2, 0, 8130, 0});
        CHECK(uOrphanClear.swallow);
        CHECK(uOrphanClear.replayTap == MouseButtonTrigger::None);
        CHECK(!proc.HasSwallowedDown(MouseButtonTrigger::XButton2));
    }

    // 10. Foreground mode evaluation (Auto vs AlwaysDefer vs AlwaysPassThrough, fullscreen game, passthrough/excluded processes)
    {
        const std::vector<std::wstring> excluded = {L"discord.exe"};
        const std::vector<std::wstring> passthrough = {L"valorant.exe", L"C:\\Games\\cs2.exe"};

        // Auto mode on desktop browser -> not bypassed, deferredTap = true
        auto dDesktop = luma::EvaluateForegroundMouseMode(
            luma::MouseButtonMode::Auto, true, L"C:\\Program Files\\Google\\Chrome\\chrome.exe",
            excluded, passthrough, false);
        CHECK(!dDesktop.bypassed && dDesktop.deferredTap);

        // Auto mode in D3D fullscreen game -> not bypassed, deferredTap = false (0ms pass-through)
        auto dFullscreen = luma::EvaluateForegroundMouseMode(
            luma::MouseButtonMode::Auto, true, L"C:\\Games\\Cyberpunk2077.exe",
            excluded, passthrough, true);
        CHECK(!dFullscreen.bypassed && !dFullscreen.deferredTap);

        // Auto mode in borderless game listed in passthrough_processes -> not bypassed, deferredTap = false
        auto dBorderless = luma::EvaluateForegroundMouseMode(
            luma::MouseButtonMode::Auto, true, L"C:\\Riot Games\\VALORANT\\live\\valorant.exe",
            excluded, passthrough, false);
        CHECK(!dBorderless.bypassed && !dBorderless.deferredTap);

        // Auto mode in excluded process -> bypassed = true, deferredTap = false
        auto dExcluded = luma::EvaluateForegroundMouseMode(
            luma::MouseButtonMode::Auto, true, L"C:\\Users\\Test\\Discord.exe",
            excluded, passthrough, false);
        CHECK(dExcluded.bypassed && !dExcluded.deferredTap);

        // AlwaysDefer ignores fullscreen & passthrough_processes, but still respects excluded_processes
        auto dAlwaysDeferGame = luma::EvaluateForegroundMouseMode(
            luma::MouseButtonMode::AlwaysDefer, true, L"C:\\Riot Games\\VALORANT\\live\\valorant.exe",
            excluded, passthrough, true);
        CHECK(!dAlwaysDeferGame.bypassed && dAlwaysDeferGame.deferredTap);
        auto dAlwaysDeferExcl = luma::EvaluateForegroundMouseMode(
            luma::MouseButtonMode::AlwaysDefer, true, L"C:\\Users\\Test\\Discord.exe",
            excluded, passthrough, false);
        CHECK(dAlwaysDeferExcl.bypassed && !dAlwaysDeferExcl.deferredTap);

        // AlwaysPassThrough disables deferredTap everywhere
        auto dAlwaysPt = luma::EvaluateForegroundMouseMode(
            luma::MouseButtonMode::AlwaysPassThrough, true, L"C:\\Program Files\\Google\\Chrome\\chrome.exe",
            excluded, passthrough, false);
        CHECK(!dAlwaysPt.bypassed && !dAlwaysPt.deferredTap);

        // No bindings -> neither bypassed nor deferred
        auto dNoBind = luma::EvaluateForegroundMouseMode(
            luma::MouseButtonMode::AlwaysDefer, false, L"C:\\Users\\Test\\Discord.exe",
            excluded, passthrough, false);
        CHECK(!dNoBind.bypassed && !dNoBind.deferredTap);
    }
}

void TestAudioControllerAndOsdSmoke() {
    luma::ComInitGuard comInit(COINIT_APARTMENTTHREADED);
    HINSTANCE hInst = GetModuleHandleW(nullptr);

    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = DefWindowProcW;
    wc.hInstance = hInst;
    wc.lpszClassName = L"LumaTray_TestAudioHost";
    RegisterClassExW(&wc);

    HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, hInst, nullptr);
    CHECK(hwnd != nullptr);

    luma::AudioController audio;
    CHECK(audio.Initialize(hwnd));
    CHECK(audio.IsInitialized());
    const auto state = audio.GetVolumeState();
    if (state.ok) {
        CHECK(state.volumePercent >= 0 && state.volumePercent <= 100);
        // Zero-delta query does not modify system volume
        const auto zeroRes = audio.AdjustVolumeByDelta(0, false);
        CHECK(zeroRes.ok);
        CHECK(zeroRes.volumePercent == state.volumePercent);
        CHECK(zeroRes.muted == state.muted);
    }
    audio.HandleEndpointChangedMessage();
    audio.Shutdown();
    CHECK(!audio.IsInitialized());
    CHECK(!audio.HasEndpoint());

    luma::OsdWindow osd;
    CHECK(osd.Initialize(hInst));
    auto pumpPaint = []() {
        MSG msg{};
        while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    };
    osd.ShowBrightness(60);
    pumpPaint();
    osd.ShowVolume(40, false);
    pumpPaint();
    osd.ShowVolume(80, false);
    pumpPaint();
    osd.ShowVolume(0, true);
    pumpPaint();
    osd.OnThemeChanged();
    pumpPaint();
    osd.Hide();
    osd.Shutdown();

    DestroyWindow(hwnd);
    UnregisterClassW(wc.lpszClassName, hInst);
}

void TestUnifiedGlobalMouseHookAndTrayNoDoubleStep() {
    HINSTANCE hInst = GetModuleHandleW(nullptr);
    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = DefWindowProcW;
    wc.hInstance = hInst;
    wc.lpszClassName = L"LumaTray_TestUnifiedHookHost";
    RegisterClassExW(&wc);

    HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, hInst, nullptr);
    CHECK(hwnd != nullptr);

    luma::GlobalMouseHook mouseHook;
    luma::TrayIcon tray;
    std::vector<int> wheelDeltas;

    luma::TrayIcon::Callbacks cb{};
    cb.onMouseWheel = [&](int delta) { wheelDeltas.push_back(delta); };
    cb.acquireExternalHoverHook = [&]() { return mouseHook.SetTrayHoverHookNeeded(true); };
    cb.releaseExternalHoverHook = [&]() { mouseHook.SetTrayHoverHookNeeded(false); };
    cb.isExternalHoverHookActive = [&]() { return mouseHook.IsHookActive(); };
    (void)tray.Initialize(hInst, hwnd, std::move(cb));

    auto cfg = luma::ConfigManager::CreateDefault();
    CHECK(mouseHook.Initialize(hwnd, cfg, [&](int nCode, WPARAM wParam, const MSLLHOOKSTRUCT* ms) {
        return tray.HandleLowLevelMouseEvent(nCode, wParam, ms);
    }));
    CHECK(mouseHook.IsHookActive());
    CHECK(tray.HasHoverHook());
    CHECK(!mouseHook.HasActiveHold());
    CHECK(!mouseHook.HandleTimer(9999, 1000));
    CHECK(mouseHook.HandleTimer(luma::GlobalMouseHook::kWatchdogTimerId, 1000));

    // Activating hover uses the unified GlobalMouseHook rather than creating a second hook;
    // WM_INPUT at same integrity level must NOT double-step.
    const RECT iconRect{100, 100, 132, 132};
    CHECK(tray.ActivateHoverForTest(iconRect, false));
    CHECK(tray.HasHoverHook());

    RAWMOUSE rmUp{};
    rmUp.usButtonFlags = RI_MOUSE_WHEEL;
    rmUp.usButtonData = static_cast<USHORT>(static_cast<short>(WHEEL_DELTA));
    CHECK(!tray.HandleRawMouseData(rmUp, POINT{110, 110}, false, false));
    CHECK(wheelDeltas.empty());

    // Exercise MouseButtonMode config updates & safe HandleReplayMessage(None)
    cfg.mouseButtonMode = luma::MouseButtonMode::AlwaysDefer;
    cfg.mouseExcludedProcesses = {L"discord.exe"};
    cfg.mousePassthroughProcesses = {L"valorant.exe"};
    mouseHook.UpdateConfig(cfg);
    CHECK(mouseHook.IsHookActive());
    cfg.mouseButtonMode = luma::MouseButtonMode::AlwaysPassThrough;
    mouseHook.UpdateConfig(cfg);
    CHECK(mouseHook.IsHookActive());
    cfg.mouseButtonMode = luma::MouseButtonMode::Auto;
    mouseHook.UpdateConfig(cfg);
    CHECK(mouseHook.IsHookActive());
    mouseHook.HandleReplayMessage(static_cast<WPARAM>(luma::MouseButtonTrigger::None));
    mouseHook.FlushLatencyLogs();

    // Verify kInjectedExtraInfo fits in 32 bits (survives Windows dwExtraInfo truncation)
    CHECK(luma::MouseChordProcessor::kInjectedExtraInfo <= 0xFFFFFFFFULL);

    // Verify QPC latency record formatter math (including synchronous SendInput where InjDown/InjUp finish before qpcSendInputEnd)
    {
        luma::MouseTapLatencyRecord rec{};
        rec.button = luma::MouseButtonTrigger::XButton1;
        rec.configuredMode = luma::MouseButtonMode::Auto;
        rec.deferredTap = true;
        rec.swallowedDown = true;
        rec.swallowedUp = true;
        rec.replayed = true;
        rec.downTick64 = 1000;
        rec.upTick64 = 1125;
        rec.downQueueLagMs = 1;
        rec.upQueueLagMs = 2;
        rec.qpcFreq = 10000000; // 10 MHz (10 ticks = 1 us)
        rec.qpcDownEnter = 10000;
        rec.qpcDownRefreshEnd = 15000; // 500 us
        rec.qpcDownExit = 16000;       // 600 us
        rec.qpcUpEnter = 20000;
        rec.qpcUpPostReplay = 21000;
        rec.qpcUpExit = 21500;         // 150 us
        rec.qpcReplayEnter = 23000;    // 200 us post_to_replay
        rec.qpcSendInputStart = 23100;
        rec.qpcInjDownEnter = 24000;
        rec.qpcInjDownExit = 24500;    // 140 us from qpcSendInputStart
        rec.qpcInjUpEnter = 25000;
        rec.qpcInjUpExit = 26000;      // 290 us from qpcSendInputStart, 600 us release_to_inj_up
        rec.qpcSendInputEnd = 26100;   // 300 us sendinput (finishes AFTER synchronous hook callbacks)
        rec.sendInputSent = 2;
        rec.injFallbackMatched = true;
        const std::string line = luma::FormatMouseTapLatencyRecord(rec);
        CHECK(line.find("btn=XButton1") != std::string::npos);
        CHECK(line.find("hold_ms=125") != std::string::npos);
        CHECK(line.find("refresh_fg_us=500") != std::string::npos);
        CHECK(line.find("post_to_replay_us=200") != std::string::npos);
        CHECK(line.find("sendinput_us=300") != std::string::npos);
        CHECK(line.find("send_to_inj_down_us=140") != std::string::npos);
        CHECK(line.find("send_to_inj_up_us=290") != std::string::npos);
        CHECK(line.find("release_to_inj_up_us=600") != std::string::npos);
        CHECK(line.find("sent=2") != std::string::npos);
        CHECK(line.find("inj_fallback=1") != std::string::npos);
        CHECK(line.find("raw_up_to_inj_up_ms=2.600") != std::string::npos);
    }

    // Regression: HandleReplayMessage synchronous LowLevelMouseProc dispatch (no UAF) & partial/failed SendInput (sent == 0 / sent == 1)
    {
        static luma::GlobalMouseHook* s_testHook = nullptr;
        s_testHook = &mouseHook;

        cfg.mouseButtonMode = luma::MouseButtonMode::AlwaysDefer;
        cfg.mouseLatencyLog = true;
        mouseHook.UpdateConfig(cfg);

        auto triggerTap = [&](luma::MouseButtonTrigger btn) {
            const WORD xBtn = (btn == luma::MouseButtonTrigger::XButton1) ? XBUTTON1 : XBUTTON2;
            MSLLHOOKSTRUCT msDown{};
            msDown.mouseData = MAKELONG(0, xBtn);
            msDown.time = GetTickCount();
            CHECK(mouseHook.DispatchLowLevelMouseForTest(WM_XBUTTONDOWN, msDown));
            MSLLHOOKSTRUCT msUp{};
            msUp.mouseData = MAKELONG(0, xBtn);
            msUp.time = GetTickCount();
            CHECK(mouseHook.DispatchLowLevelMouseForTest(WM_XBUTTONUP, msUp));
        };

        // Case A: sent == 2 with synchronous LowLevelMouseProc erasing from pendingReplayTraces_ inside ReplayTapFn
        mouseHook.SetReplayTapFnForTest([](luma::MouseButtonTrigger btn) noexcept -> UINT {
            const WORD xBtn = (btn == luma::MouseButtonTrigger::XButton1) ? XBUTTON1 : XBUTTON2;
            MSLLHOOKSTRUCT injDown{};
            injDown.flags = LLMHF_INJECTED;
            injDown.mouseData = MAKELONG(0, xBtn);
            injDown.dwExtraInfo = luma::MouseChordProcessor::kInjectedExtraInfo;
            s_testHook->DispatchLowLevelMouseForTest(WM_XBUTTONDOWN, injDown);

            MSLLHOOKSTRUCT injUp{};
            injUp.flags = LLMHF_INJECTED;
            injUp.mouseData = MAKELONG(0, xBtn);
            injUp.dwExtraInfo = luma::MouseChordProcessor::kInjectedExtraInfo;
            s_testHook->DispatchLowLevelMouseForTest(WM_XBUTTONUP, injUp);
            return 2;
        });

        triggerTap(luma::MouseButtonTrigger::XButton1);
        CHECK(mouseHook.PendingReplayTraceCountForTest() == 1);
        mouseHook.HandleReplayMessage(static_cast<WPARAM>(luma::MouseButtonTrigger::XButton1));
        CHECK(mouseHook.PendingReplayTraceCountForTest() == 0);
        CHECK(mouseHook.PendingGuardDownForTest(luma::MouseButtonTrigger::XButton1) == 0);
        CHECK(mouseHook.PendingGuardUpForTest(luma::MouseButtonTrigger::XButton1) == 0);
        CHECK(!mouseHook.CompletedLatencyLogsForTest().empty());
        if (!mouseHook.CompletedLatencyLogsForTest().empty()) {
            const auto& rec = mouseHook.CompletedLatencyLogsForTest().back();
            CHECK(rec.sendInputSent == 2);
            CHECK(rec.qpcSendInputEnd >= rec.qpcInjUpExit);
            CHECK(rec.qpcInjDownExit > 0);
            CHECK(rec.qpcInjUpExit > 0);
        }

        // Case B: sent == 0 (SendInput failed completely) -> guards & pendingReplayTraces_ cleaned up
        mouseHook.SetReplayTapFnForTest([](luma::MouseButtonTrigger) noexcept -> UINT {
            return 0;
        });
        const size_t beforeZero = mouseHook.CompletedLatencyLogsForTest().size();
        triggerTap(luma::MouseButtonTrigger::XButton1);
        CHECK(mouseHook.PendingReplayTraceCountForTest() == 1);
        mouseHook.HandleReplayMessage(static_cast<WPARAM>(luma::MouseButtonTrigger::XButton1));
        CHECK(mouseHook.PendingReplayTraceCountForTest() == 0);
        CHECK(mouseHook.PendingGuardDownForTest(luma::MouseButtonTrigger::XButton1) == 0);
        CHECK(mouseHook.PendingGuardUpForTest(luma::MouseButtonTrigger::XButton1) == 0);
        CHECK(mouseHook.CompletedLatencyLogsForTest().size() == beforeZero + 1);
        if (mouseHook.CompletedLatencyLogsForTest().size() == beforeZero + 1) {
            CHECK(mouseHook.CompletedLatencyLogsForTest().back().sendInputSent == 0);
        }

        // Case C: sent == 1 (only DOWN dispatched, UP failed) -> pendingUp cleared & trace finalized
        mouseHook.SetReplayTapFnForTest([](luma::MouseButtonTrigger btn) noexcept -> UINT {
            const WORD xBtn = (btn == luma::MouseButtonTrigger::XButton1) ? XBUTTON1 : XBUTTON2;
            MSLLHOOKSTRUCT injDown{};
            injDown.flags = LLMHF_INJECTED;
            injDown.mouseData = MAKELONG(0, xBtn);
            injDown.dwExtraInfo = luma::MouseChordProcessor::kInjectedExtraInfo;
            s_testHook->DispatchLowLevelMouseForTest(WM_XBUTTONDOWN, injDown);
            return 1;
        });
        const size_t beforeOne = mouseHook.CompletedLatencyLogsForTest().size();
        triggerTap(luma::MouseButtonTrigger::XButton1);
        CHECK(mouseHook.PendingReplayTraceCountForTest() == 1);
        mouseHook.HandleReplayMessage(static_cast<WPARAM>(luma::MouseButtonTrigger::XButton1));
        CHECK(mouseHook.PendingReplayTraceCountForTest() == 0);
        CHECK(mouseHook.PendingGuardDownForTest(luma::MouseButtonTrigger::XButton1) == 0);
        CHECK(mouseHook.PendingGuardUpForTest(luma::MouseButtonTrigger::XButton1) == 0);
        CHECK(mouseHook.CompletedLatencyLogsForTest().size() == beforeOne + 1);
        if (mouseHook.CompletedLatencyLogsForTest().size() == beforeOne + 1) {
            CHECK(mouseHook.CompletedLatencyLogsForTest().back().sendInputSent == 1);
        }

        mouseHook.SetReplayTapFnForTest(nullptr);
        // Drain any posted WM_APP_MOUSE_CHORD_REPLAY / WM_APP_MOUSE_LATENCY_FLUSH without triggering real SendInput
        MSG msg{};
        while (PeekMessageW(&msg, hwnd, 0, 0, PM_REMOVE)) {}
        s_testHook = nullptr;
    }

    // Regression: MonitorManager pending-write overlay prevents stale refresh from reverting UI brightness,
    // and SyncEngine::SetMonitors clears anti-loop suppression if internal brightness reverts on write failure
    {
        auto mons = MakeTestMonitors(50, 30, 80);
        std::unordered_map<std::wstring, luma::MonitorManager::PendingWriteState> pending;
        pending[L"INTERNAL"] = {1, 75};
        pending[L"EXT_DDC"] = {2, 90};
        luma::MonitorManager::ApplyPendingWritesOverlay(mons, pending);
        CHECK(mons[0].brightness == 75);
        CHECK(mons[1].brightness == 90);
        CHECK(mons[2].brightness == 80);

        auto syncCfg = luma::ConfigManager::CreateDefault();
        luma::SyncEngine eng(syncCfg);
        eng.SetMonitors(MakeTestMonitors(50, 50, 50));
        auto stepRes = eng.AdjustBrightnessByDelta(10, 1000);
        CHECK(stepRes.writes.size() == 3);
        CHECK(eng.IsIgnoringInternal(1100));
        // Simulate write failure reverting internal brightness back to 50
        eng.SetMonitors(MakeTestMonitors(50, 50, 50));
        CHECK(!eng.IsIgnoringInternal(1100));
    }

    // Disabling all mouse shortcuts unhooks when tray hover stops, and re-hooks only during tray hover
    cfg.mouseShortcuts.clear();
    mouseHook.UpdateConfig(cfg);
    CHECK(mouseHook.IsHookActive()); // still hovering
    tray.Shutdown();
    CHECK(!mouseHook.IsHookActive()); // hover stopped -> unhooked

    mouseHook.Shutdown();
    CHECK(!mouseHook.IsHookActive());

    DestroyWindow(hwnd);
    UnregisterClassW(wc.lpszClassName, hInst);
}

} // namespace

int main() {
    try {
        TestConfig();
        TestSyncEngineAbsoluteAndAntiLoop();
        TestSyncEngineRelativeAndPerMonitor();
        TestHidProcessorRepeatAndCustom();
        TestCoalescingQueue();
        TestDisplayTopologyAndWmiMatching();
        TestTwinkleTrayExternalMonitorMatchingAndRules();
        TestEdgeCases();
        TestFlyoutWindowDpiAndLayout();
        TestHidListenerRegisterUnregister();
        TestMonitorManagerLiveRefresh();
        TestMonitorManagerWorkerWriteFailureAndSeqRace();
        TestTrayWheelAndDeltaSync();
        TestElevationUipiAndStartupHelpers();
        TestMouseChordProcessorAndExcludedProcesses();
        TestAudioControllerAndOsdSmoke();
        TestUnifiedGlobalMouseHookAndTrayNoDoubleStep();

        if (g_failures == 0) {
            std::cout << "All LumaTray unit tests PASSED.\n";
            return 0;
        }
        std::cerr << g_failures << " test check(s) FAILED.\n";
        return 1;
    } catch (const std::exception& e) {
        std::cerr << "Unhandled exception: " << e.what() << "\n";
        return 1;
    } catch (...) {
        std::cerr << "Unhandled unknown exception.\n";
        return 1;
    }
}
