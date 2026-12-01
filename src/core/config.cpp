#include "core/config.h"

#include <shlobj.h>

#include <algorithm>
#include <cctype>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <sstream>

namespace luma {
namespace {

std::string Trim(std::string s) {
    auto notSpace = [](unsigned char ch) { return !std::isspace(ch); };
    s.erase(s.begin(), std::find_if(s.begin(), s.end(), notSpace));
    s.erase(std::find_if(s.rbegin(), s.rend(), notSpace).base(), s.end());
    return s;
}

std::string ToLower(std::string s) {
    for (char& ch : s) {
        ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
    }
    return s;
}

bool ParseBool(const std::string& val, bool fallback) {
    const std::string low = ToLower(Trim(val));
    if (low == "1" || low == "true" || low == "yes" || low == "on") return true;
    if (low == "0" || low == "false" || low == "no" || low == "off") return false;
    return fallback;
}

bool ParseInt(const std::string& val, int& out) {
    const std::string t = Trim(val);
    if (t.empty()) return false;
    char* end = nullptr;
    const long v = std::strtol(t.c_str(), &end, 0);
    if (end == t.c_str() || *end != '\0') return false;
    out = static_cast<int>(v);
    return true;
}

bool ParseDecimalInt(const std::string& val, int& out) {
    const std::string t = Trim(val);
    if (t.empty()) return false;
    char* end = nullptr;
    const long v = std::strtol(t.c_str(), &end, 10);
    if (end == t.c_str() || *end != '\0') return false;
    out = static_cast<int>(v);
    return true;
}

bool ParseUInt16(const std::string& val, uint16_t& out) {
    int v = 0;
    if (!ParseInt(val, v) || v < 0 || v > 0xFFFF) return false;
    out = static_cast<uint16_t>(v);
    return true;
}

std::vector<std::string> SplitComma(const std::string& s) {
    std::vector<std::string> parts;
    std::stringstream ss(s);
    std::string item;
    while (std::getline(ss, item, ',')) {
        parts.push_back(Trim(item));
    }
    return parts;
}

std::wstring Utf8ToWide(const std::string& utf8) {
    if (utf8.empty()) return {};
    const int needed = MultiByteToWideChar(CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), nullptr, 0);
    if (needed <= 0) return {};
    std::wstring out(static_cast<size_t>(needed), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), out.data(), needed);
    return out;
}

std::string WideToUtf8(const std::wstring& wide) {
    if (wide.empty()) return {};
    const int needed = WideCharToMultiByte(CP_UTF8, 0, wide.data(), static_cast<int>(wide.size()), nullptr, 0, nullptr, nullptr);
    if (needed <= 0) return {};
    std::string out(static_cast<size_t>(needed), '\0');
    WideCharToMultiByte(CP_UTF8, 0, wide.data(), static_cast<int>(wide.size()), out.data(), needed, nullptr, nullptr);
    return out;
}

std::vector<std::wstring> ParseExcludedProcesses(const std::string& val) {
    std::vector<std::wstring> out;
    for (auto part : SplitComma(val)) {
        if (part.size() >= 2 && part.front() == '"' && part.back() == '"') {
            part = Trim(part.substr(1, part.size() - 2));
        }
        if (!part.empty()) {
            std::wstring w = Utf8ToWide(part);
            if (!w.empty()) {
                out.push_back(std::move(w));
            }
        }
    }
    return out;
}

bool ParseBinding(const std::string& val, HidBinding& out) {
    auto parts = SplitComma(val);
    if (parts.size() < 3) return false;

    HidBinding b{};
    if (!ParseUInt16(parts[0], b.usagePage)) return false;
    if (!ParseUInt16(parts[1], b.usage)) return false;

    const std::string act = ToLower(parts[2]);
    if (act == "up" || act == "inc" || act == "increment" || act == "brightness_up") {
        b.action = HidAction::BrightnessUp;
    } else if (act == "down" || act == "dec" || act == "decrement" || act == "brightness_down") {
        b.action = HidAction::BrightnessDown;
    } else {
        return false;
    }

    if (parts.size() >= 4) {
        const std::string mode = ToLower(parts[3]);
        if (mode == "button" || mode == "btn") {
            b.mode = HidValueMode::Button;
        } else if (mode == "delta" || mode == "relative" || mode == "rel") {
            b.mode = HidValueMode::RelativeDelta;
        } else if (mode == "abs" || mode == "absolute") {
            b.mode = HidValueMode::AbsoluteValue;
        } else {
            return false;
        }
    }

    if (parts.size() >= 5) {
        int step = 0;
        if (ParseInt(parts[4], step)) {
            b.stepOverride = std::clamp(step, 0, 50);
        }
    }
    if (parts.size() >= 6) {
        ParseUInt16(parts[5], b.vendorId);
    }
    if (parts.size() >= 7) {
        ParseUInt16(parts[6], b.productId);
    }

    out = b;
    return true;
}

std::vector<HidBinding> DefaultBindings() {
    return {
        HidBinding{0x0C, 0x6F, HidAction::BrightnessUp,   HidValueMode::Button, 0, 0, 0},
        HidBinding{0x0C, 0x70, HidAction::BrightnessDown, HidValueMode::Button, 0, 0, 0},
    };
}

std::vector<MouseShortcutBinding> DefaultMouseShortcuts() {
    return {
        MouseShortcutBinding{MouseButtonTrigger::XButton1, MouseMod_None, MouseChordTarget::Brightness, 0, false},
        MouseShortcutBinding{MouseButtonTrigger::XButton2, MouseMod_None, MouseChordTarget::Volume, 0, false},
    };
}

bool ParseMouseTrigger(const std::string& raw, MouseButtonTrigger& outButton, uint8_t& outModifiers) {
    const std::string low = ToLower(Trim(raw));
    if (low.empty()) {
        return false;
    }
    if (low == "none" || low == "disabled" || low == "off") {
        outButton = MouseButtonTrigger::None;
        outModifiers = MouseMod_None;
        return true;
    }

    MouseButtonTrigger btn = MouseButtonTrigger::None;
    uint8_t mods = MouseMod_None;

    std::stringstream ss(low);
    std::string token;
    while (std::getline(ss, token, '+')) {
        token = Trim(token);
        if (token.empty()) {
            return false;
        }
        if (token == "wheel" || token == "scroll") {
            continue;
        }
        if (token == "ctrl" || token == "control") {
            mods |= MouseMod_Ctrl;
        } else if (token == "alt" || token == "menu") {
            mods |= MouseMod_Alt;
        } else if (token == "shift") {
            mods |= MouseMod_Shift;
        } else if (token == "win" || token == "super" || token == "lwin" || token == "rwin") {
            mods |= MouseMod_Win;
        } else if (token == "x1" || token == "xbutton1" || token == "mouse4" || token == "mb4" || token == "back") {
            if (btn != MouseButtonTrigger::None) return false;
            btn = MouseButtonTrigger::XButton1;
        } else if (token == "x2" || token == "xbutton2" || token == "mouse5" || token == "mb5" || token == "forward") {
            if (btn != MouseButtonTrigger::None) return false;
            btn = MouseButtonTrigger::XButton2;
        } else if (token == "middle" || token == "mbutton" || token == "mouse3" || token == "mb3") {
            if (btn != MouseButtonTrigger::None) return false;
            btn = MouseButtonTrigger::Middle;
        } else if (token == "right" || token == "rbutton" || token == "mouse2" || token == "mb2") {
            if (btn != MouseButtonTrigger::None) return false;
            btn = MouseButtonTrigger::Right;
        } else {
            return false;
        }
    }

    if (btn == MouseButtonTrigger::None && mods == MouseMod_None) {
        return false;
    }

    outButton = btn;
    outModifiers = mods;
    return true;
}

bool ParseMouseTarget(const std::string& raw, MouseChordTarget& outTarget) {
    const std::string low = ToLower(Trim(raw));
    if (low == "brightness" || low == "bright" || low == "luma" || low == "display") {
        outTarget = MouseChordTarget::Brightness;
        return true;
    }
    if (low == "volume" || low == "vol" || low == "audio" || low == "sound") {
        outTarget = MouseChordTarget::Volume;
        return true;
    }
    if (low == "none" || low == "disabled" || low == "off") {
        outTarget = MouseChordTarget::None;
        return true;
    }
    return false;
}

bool ParseMouseBinding(const std::string& val, MouseShortcutBinding& out, bool& outExplicitNone) {
    auto parts = SplitComma(val);
    if (parts.size() < 2) {
        return false;
    }

    MouseButtonTrigger btn = MouseButtonTrigger::None;
    uint8_t mods = MouseMod_None;
    if (!ParseMouseTrigger(parts[0], btn, mods)) {
        return false;
    }

    MouseChordTarget target = MouseChordTarget::None;
    if (!ParseMouseTarget(parts[1], target)) {
        return false;
    }

    if ((btn == MouseButtonTrigger::None && mods == MouseMod_None) || target == MouseChordTarget::None) {
        out = {};
        outExplicitNone = true;
        return true;
    }

    MouseShortcutBinding b{};
    b.button = btn;
    b.modifiers = mods;
    b.target = target;

    if (parts.size() >= 3 && !parts[2].empty()) {
        int step = 0;
        if (!ParseDecimalInt(parts[2], step)) {
            return false;
        }
        b.stepOverride = std::clamp(step, 0, 50);
    }

    if (parts.size() >= 4 && !parts[3].empty()) {
        const std::string inv = ToLower(parts[3]);
        if (inv == "invert" || inv == "reverse" || inv == "inverted" || inv == "rev") {
            b.invert = true;
        } else if (inv == "normal") {
            b.invert = false;
        } else {
            b.invert = ParseBool(inv, false);
        }
    }

    out = b;
    outExplicitNone = false;
    return true;
}

std::string SerializeMouseTrigger(const MouseShortcutBinding& b) {
    if (b.button == MouseButtonTrigger::None && b.modifiers == MouseMod_None) {
        return "none";
    }
    std::string s;
    auto append = [&s](const char* tok) {
        if (!s.empty()) s += "+";
        s += tok;
    };
    if (b.modifiers & MouseMod_Ctrl) append("ctrl");
    if (b.modifiers & MouseMod_Alt) append("alt");
    if (b.modifiers & MouseMod_Shift) append("shift");
    if (b.modifiers & MouseMod_Win) append("win");

    switch (b.button) {
        case MouseButtonTrigger::XButton1: append("mouse4"); break;
        case MouseButtonTrigger::XButton2: append("mouse5"); break;
        case MouseButtonTrigger::Middle:   append("middle"); break;
        case MouseButtonTrigger::Right:    append("right"); break;
        case MouseButtonTrigger::None:
        default:
            append("wheel");
            break;
    }
    return s;
}

} // namespace

std::wstring ConfigManager::GetDefaultConfigDir() {
    PWSTR appDataPath = nullptr;
    std::wstring dir;
    if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_RoamingAppData, 0, nullptr, &appDataPath)) && appDataPath) {
        dir = appDataPath;
        CoTaskMemFree(appDataPath);
    } else if (const wchar_t* env = _wgetenv(L"APPDATA")) {
        dir = env;
    } else {
        dir = L".";
    }
    if (!dir.empty() && dir.back() != L'\\' && dir.back() != L'/') {
        dir += L'\\';
    }
    dir += L"LumaTray";
    return dir;
}

std::wstring ConfigManager::GetDefaultConfigPath() {
    return GetDefaultConfigDir() + L"\\config.ini";
}

std::wstring ConfigManager::GetInspectorLogPath() {
    return GetDefaultConfigDir() + L"\\hid_inspector.log";
}

std::wstring ConfigManager::GetMouseLatencyLogPath() {
    return GetDefaultConfigDir() + L"\\mouse_latency.log";
}

AppConfig ConfigManager::CreateDefault() {
    AppConfig cfg{};
    cfg.syncMode = SyncMode::Absolute;
    cfg.hidStep = 10;
    cfg.showOsd = true;
    cfg.hidInspector = false;
    cfg.mouseBrightnessStep = 5;
    cfg.mouseVolumeStep = 2;
    cfg.mouseShortcuts = DefaultMouseShortcuts();
    cfg.mouseButtonMode = MouseButtonMode::Auto;
    cfg.mouseLatencyLog = true;
    cfg.mouseExcludedProcesses.clear();
    cfg.mousePassthroughProcesses.clear();
    cfg.hidBindings = DefaultBindings();
    return cfg;
}

AppConfig ConfigManager::ParseIni(const std::string& content) {
    AppConfig cfg = CreateDefault();
    bool sawHidBindingsSection = false;
    std::vector<HidBinding> parsedBindings;

    bool sawMouseBindingKey = false;
    std::vector<MouseShortcutBinding> parsedMouseBindings;
    bool hasLegacyX1 = false;
    bool legacyX1Val = true;
    bool hasLegacyX2 = false;
    bool legacyX2Val = true;

    std::string cleanContent = content;
    if (cleanContent.size() >= 3 &&
        static_cast<unsigned char>(cleanContent[0]) == 0xEF &&
        static_cast<unsigned char>(cleanContent[1]) == 0xBB &&
        static_cast<unsigned char>(cleanContent[2]) == 0xBF) {
        cleanContent.erase(0, 3);
    }

    std::stringstream ss(cleanContent);
    std::string line;
    std::string currentSection;

    while (std::getline(ss, line)) {
        line = Trim(line);
        if (line.empty() || line[0] == '#' || line[0] == ';') {
            continue;
        }
        if (line.front() == '[' && line.back() == ']') {
            currentSection = ToLower(Trim(line.substr(1, line.size() - 2)));
            if (currentSection == "hidbindings") {
                sawHidBindingsSection = true;
            }
            continue;
        }

        const auto eqPos = line.find('=');
        if (eqPos == std::string::npos) {
            continue;
        }
        const std::string key = ToLower(Trim(line.substr(0, eqPos)));
        const std::string val = Trim(line.substr(eqPos + 1));

        if (currentSection == "general" || currentSection.empty()) {
            if (key == "sync_mode") {
                const std::string low = ToLower(val);
                if (low == "relative" || low == "rel") {
                    cfg.syncMode = SyncMode::Relative;
                } else if (low == "absolute" || low == "abs") {
                    cfg.syncMode = SyncMode::Absolute;
                }
            } else if (key == "hid_step") {
                int step = 0;
                if (ParseDecimalInt(val, step)) {
                    cfg.hidStep = std::clamp(step, 1, 50);
                }
            } else if (key == "show_osd") {
                cfg.showOsd = ParseBool(val, cfg.showOsd);
            } else if (key == "hid_inspector") {
                cfg.hidInspector = ParseBool(val, cfg.hidInspector);
            }
        } else if (currentSection == "mouseshortcuts") {
            if (key.rfind("binding", 0) == 0) {
                MouseShortcutBinding b{};
                bool explicitNone = false;
                if (ParseMouseBinding(val, b, explicitNone)) {
                    sawMouseBindingKey = true;
                    if (!explicitNone) {
                        parsedMouseBindings.push_back(b);
                    }
                }
            } else if (key == "xbutton1_brightness") {
                hasLegacyX1 = true;
                legacyX1Val = ParseBool(val, true);
            } else if (key == "xbutton2_volume") {
                hasLegacyX2 = true;
                legacyX2Val = ParseBool(val, true);
            } else if (key == "brightness_step") {
                int step = 0;
                if (ParseDecimalInt(val, step)) {
                    cfg.mouseBrightnessStep = std::clamp(step, 1, 50);
                }
            } else if (key == "volume_step") {
                int step = 0;
                if (ParseDecimalInt(val, step)) {
                    cfg.mouseVolumeStep = std::clamp(step, 1, 50);
                }
            } else if (key == "excluded_processes") {
                cfg.mouseExcludedProcesses = ParseExcludedProcesses(val);
            } else if (key == "button_mode") {
                const std::string modeLow = ToLower(Trim(val));
                if (modeLow == "auto") {
                    cfg.mouseButtonMode = MouseButtonMode::Auto;
                } else if (modeLow == "defer" || modeLow == "deferred" ||
                           modeLow == "always_defer" || modeLow == "always-defer") {
                    cfg.mouseButtonMode = MouseButtonMode::AlwaysDefer;
                } else if (modeLow == "passthrough" || modeLow == "pass_through" ||
                           modeLow == "pass-through" || modeLow == "always_passthrough" ||
                           modeLow == "always_pass_through" || modeLow == "always-passthrough" ||
                           modeLow == "always-pass-through" || modeLow == "0ms") {
                    cfg.mouseButtonMode = MouseButtonMode::AlwaysPassThrough;
                }
            } else if (key == "passthrough_processes") {
                cfg.mousePassthroughProcesses = ParseExcludedProcesses(val);
            } else if (key == "latency_log") {
                cfg.mouseLatencyLog = ParseBool(val, cfg.mouseLatencyLog);
            }
        } else if (currentSection == "hidbindings") {
            HidBinding b{};
            if (ParseBinding(val, b)) {
                parsedBindings.push_back(b);
            }
        }
    }

    if (sawHidBindingsSection) {
        cfg.hidBindings = std::move(parsedBindings);
    }

    if (sawMouseBindingKey) {
        cfg.mouseShortcuts = std::move(parsedMouseBindings);
    } else if (hasLegacyX1 || hasLegacyX2) {
        cfg.mouseShortcuts.clear();
        if (!hasLegacyX1 || legacyX1Val) {
            cfg.mouseShortcuts.push_back(
                MouseShortcutBinding{MouseButtonTrigger::XButton1, MouseMod_None, MouseChordTarget::Brightness, 0, false});
        }
        if (!hasLegacyX2 || legacyX2Val) {
            cfg.mouseShortcuts.push_back(
                MouseShortcutBinding{MouseButtonTrigger::XButton2, MouseMod_None, MouseChordTarget::Volume, 0, false});
        }
    }

    return cfg;
}

std::string ConfigManager::SerializeIni(const AppConfig& config) {
    std::ostringstream out;
    out << "# LumaTray Configuration\n";
    out << "[General]\n";
    out << "sync_mode=" << (config.syncMode == SyncMode::Absolute ? "absolute" : "relative") << "\n";
    out << "hid_step=" << std::clamp(config.hidStep, 1, 50) << "\n";
    out << "show_osd=" << (config.showOsd ? 1 : 0) << "\n";
    out << "hid_inspector=" << (config.hidInspector ? 1 : 0) << "\n\n";

    out << "[MouseShortcuts]\n";
    out << "# Format: bindingN=trigger,target(brightness|volume|none),step_override(0=default),invert(0|1)\n";
    out << "# Triggers: mouse4 (xbutton1), mouse5 (xbutton2), middle, right, ctrl, alt, shift, win, or combinations like ctrl+mouse4, ctrl+wheel\n";
    size_t emittedCount = 0;
    for (const auto& b : config.mouseShortcuts) {
        if (b.target == MouseChordTarget::None ||
            (b.button == MouseButtonTrigger::None && b.modifiers == MouseMod_None)) {
            continue;
        }
        const char* targetStr = (b.target == MouseChordTarget::Brightness) ? "brightness" : "volume";
        out << "binding" << emittedCount++ << "="
            << SerializeMouseTrigger(b) << ","
            << targetStr << ","
            << std::clamp(b.stepOverride, 0, 50) << ","
            << (b.invert ? 1 : 0)
            << "\n";
    }
    if (emittedCount == 0) {
        out << "binding0=none,none,0,0\n";
    }
    out << "brightness_step=" << std::clamp(config.mouseBrightnessStep, 1, 50) << "\n";
    out << "volume_step=" << std::clamp(config.mouseVolumeStep, 1, 50) << "\n";
    out << "excluded_processes=";
    bool firstProc = true;
    for (const auto& proc : config.mouseExcludedProcesses) {
        const std::string utf8 = Trim(WideToUtf8(proc));
        if (utf8.empty()) continue;
        if (!firstProc) out << ",";
        out << utf8;
        firstProc = false;
    }
    out << "\n";
    const char* buttonModeStr = "auto";
    if (config.mouseButtonMode == MouseButtonMode::AlwaysDefer) {
        buttonModeStr = "defer";
    } else if (config.mouseButtonMode == MouseButtonMode::AlwaysPassThrough) {
        buttonModeStr = "passthrough";
    }
    out << "button_mode=" << buttonModeStr << "\n";
    out << "latency_log=" << (config.mouseLatencyLog ? 1 : 0) << "\n";
    out << "passthrough_processes=";
    bool firstPassthrough = true;
    for (const auto& proc : config.mousePassthroughProcesses) {
        const std::string utf8 = Trim(WideToUtf8(proc));
        if (utf8.empty()) continue;
        if (!firstPassthrough) out << ",";
        out << utf8;
        firstPassthrough = false;
    }
    out << "\n\n";

    out << "[HidBindings]\n";
    out << "# Format: usage_page,usage,action(up|down),mode(button|delta|abs),step_override(0=default),vid(0=any),pid(0=any)\n";
    for (size_t i = 0; i < config.hidBindings.size(); ++i) {
        const auto& b = config.hidBindings[i];
        const char* actStr = (b.action == HidAction::BrightnessUp) ? "up" : "down";
        const char* modeStr = "button";
        if (b.mode == HidValueMode::RelativeDelta) modeStr = "delta";
        else if (b.mode == HidValueMode::AbsoluteValue) modeStr = "abs";

        out << "binding" << i << "="
            << "0x" << std::uppercase << std::hex << std::setw(2) << std::setfill('0') << b.usagePage << ","
            << "0x" << std::setw(2) << std::setfill('0') << b.usage << ","
            << actStr << ","
            << modeStr << ","
            << std::dec << b.stepOverride << ","
            << "0x" << std::hex << std::setw(4) << std::setfill('0') << b.vendorId << ","
            << "0x" << std::setw(4) << std::setfill('0') << b.productId
            << "\n";
    }
    return out.str();
}

bool ConfigManager::LoadFromFile(const std::wstring& path, AppConfig& outConfig) {
    std::ifstream in{std::filesystem::path(path), std::ios::binary};
    if (!in.is_open()) {
        return false;
    }
    std::ostringstream ss;
    ss << in.rdbuf();
    outConfig = ParseIni(ss.str());
    return true;
}

bool ConfigManager::SaveToFile(const std::wstring& path, const AppConfig& config) {
    std::error_code ec;
    const std::filesystem::path fsPath(path);
    if (fsPath.has_parent_path()) {
        std::filesystem::create_directories(fsPath.parent_path(), ec);
        if (ec) return false;
    }
    std::ofstream out{fsPath, std::ios::binary | std::ios::trunc};
    if (!out.is_open()) {
        return false;
    }
    const std::string data = SerializeIni(config);
    out.write(data.data(), static_cast<std::streamsize>(data.size()));
    return out.good();
}

AppConfig ConfigManager::LoadOrCreateDefault(const std::wstring& path) {
    AppConfig cfg{};
    if (LoadFromFile(path, cfg)) {
        return cfg;
    }
    cfg = CreateDefault();
    SaveToFile(path, cfg);
    return cfg;
}

} // namespace luma
