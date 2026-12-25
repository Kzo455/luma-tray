//! Background worker thread managing display enumeration and brightness writes.
//! Mirror of `src/display/monitor_manager.h` and `src/display/monitor_manager.cpp`.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoInitializeEx, CoInitializeSecurity, CoUninitialize, COINIT_MULTITHREADED, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW};

use crate::core::sync_engine::BrightnessWriteOp;
use crate::core::types::{clamp_brightness, BackendType, MonitorInfo, WM_APP_MONITORS_UPDATED};
use crate::display::coalescing_queue::{BrightnessCommand, CoalescingQueue};
use crate::display::ddcci_backend::DdcCiBackend;
use crate::display::display_topology::DisplayTopology;
use crate::display::hdr_backend::HdrSdrBackend;
use crate::display::wmi_backend::WmiBackend;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingWriteState {
    pub seq: u64,
    pub target_brightness: i32,
}

impl Default for PendingWriteState {
    fn default() -> Self {
        Self {
            seq: 0,
            target_brightness: 50,
        }
    }
}

pub type WriteFnForTest = Box<dyn FnMut(&MonitorInfo, i32) -> bool + Send>;

#[derive(Default)]
struct SharedState {
    monitors_snapshot: Vec<MonitorInfo>,
    pending_writes: HashMap<String, PendingWriteState>,
    next_write_seq: u64,
}

struct ComInitGuard {
    should_uninit: bool,
}

impl ComInitGuard {
    fn new_mta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

pub struct MonitorManager {
    queue: Arc<CoalescingQueue>,
    shared: Arc<Mutex<SharedState>>,
    running: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Default for MonitorManager {
    fn default() -> Self {
        Self::new()
    }
}

impl MonitorManager {
    pub fn new() -> Self {
        Self {
            queue: Arc::new(CoalescingQueue::new()),
            shared: Arc::new(Mutex::new(SharedState::default())),
            running: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }

    pub fn start(&mut self, notify_hwnd: HWND) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            shared.pending_writes.clear();
            shared.next_write_seq = 0;
        }
        self.queue.reset();
        self.queue.push_refresh();

        let hwnd_raw = notify_hwnd.0 as isize;
        let queue = Arc::clone(&self.queue);
        let shared = Arc::clone(&self.shared);
        self.worker = Some(thread::spawn(move || {
            worker_loop(hwnd_raw, queue, shared, Vec::new(), None);
        }));
    }

    pub fn start_with_test_monitors(
        &mut self,
        notify_hwnd: HWND,
        monitors: Vec<MonitorInfo>,
        write_fn: WriteFnForTest,
    ) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let worker_monitors = monitors.clone();
        {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            shared.monitors_snapshot = monitors;
            shared.pending_writes.clear();
            shared.next_write_seq = 0;
        }
        self.queue.reset();

        let hwnd_raw = notify_hwnd.0 as isize;
        let queue = Arc::clone(&self.queue);
        let shared = Arc::clone(&self.shared);
        self.worker = Some(thread::spawn(move || {
            worker_loop(hwnd_raw, queue, shared, worker_monitors, Some(write_fn));
        }));
    }

    pub fn stop(&mut self) {
        if !self.running.swap(false, Ordering::SeqCst) {
            return;
        }
        self.queue.push_stop();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }

    pub fn request_refresh(&self) {
        if !self.running.load(Ordering::SeqCst) {
            return;
        }
        self.queue.push_refresh();
    }

    pub fn enqueue_writes(&self, ops: &[BrightnessWriteOp]) {
        if !self.running.load(Ordering::SeqCst) || ops.is_empty() {
            return;
        }
        let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        for op in ops {
            let target = clamp_brightness(op.target_brightness, 0, 100);
            let mut seq = shared.next_write_seq.wrapping_add(1);
            if seq == 0 {
                seq = 1;
            }
            shared.next_write_seq = seq;
            shared.pending_writes.insert(
                op.monitor_id.clone(),
                PendingWriteState {
                    seq,
                    target_brightness: target,
                },
            );
            self.queue.push_brightness(op.monitor_id.clone(), target, seq);
        }
    }

    pub fn get_monitors_snapshot(&self) -> Vec<MonitorInfo> {
        let shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let mut snapshot = shared.monitors_snapshot.clone();
        Self::apply_pending_writes_overlay(&mut snapshot, &shared.pending_writes);
        snapshot
    }

    pub fn apply_pending_writes_overlay(
        monitors: &mut [MonitorInfo],
        pending: &HashMap<String, PendingWriteState>,
    ) {
        if pending.is_empty() {
            return;
        }
        for m in monitors {
            if !m.supports_brightness {
                continue;
            }
            if let Some(state) = pending.get(&m.id) {
                m.brightness = clamp_brightness(state.target_brightness, 0, 100);
            }
        }
    }
}

impl Drop for MonitorManager {
    fn drop(&mut self) {
        self.stop();
    }
}

fn worker_loop(
    notify_hwnd_raw: isize,
    queue: Arc<CoalescingQueue>,
    shared: Arc<Mutex<SharedState>>,
    mut worker_monitors: Vec<MonitorInfo>,
    mut write_fn_for_test: Option<WriteFnForTest>,
) {
    let _com_init = ComInitGuard::new_mta();
    // CoInitializeSecurity can only succeed once per process; RPC_E_TOO_LATE is expected if already set.
    unsafe {
        let _ = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        );
    }

    let mut wmi = WmiBackend::new();
    let mut ddc = DdcCiBackend::new();
    let notify_hwnd = HWND(notify_hwnd_raw as *mut c_void);

    loop {
        let (_cont, stop, refresh, writes) = queue.wait_and_pop_batch();
        if stop {
            break;
        }

        if refresh {
            perform_refresh(&mut wmi, &mut ddc, &shared, &mut worker_monitors);
        }

        let mut write_reverted = false;
        for cmd in &writes {
            if perform_write(
                cmd,
                &mut wmi,
                &mut ddc,
                &shared,
                &mut worker_monitors,
                &mut write_fn_for_test,
            ) {
                write_reverted = true;
            }
        }

        if (refresh || write_reverted)
            && !notify_hwnd.0.is_null()
            && unsafe { IsWindow(Some(notify_hwnd)).as_bool() }
        {
            unsafe {
                let _ = PostMessageW(
                    Some(notify_hwnd),
                    WM_APP_MONITORS_UPDATED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    ddc.clear();
    wmi.reset();
}

fn perform_refresh(
    wmi: &mut WmiBackend,
    ddc: &mut DdcCiBackend,
    shared: &Arc<Mutex<SharedState>>,
    worker_monitors: &mut Vec<MonitorInfo>,
) {
    ddc.clear();

    let targets = DisplayTopology::enumerate_active_displays();
    let wmi_list = wmi.enumerate();
    let wmi_names = wmi.enumerate_friendly_names();

    let mut wmi_claimed = vec![false; wmi_list.len()];
    let mut wmi_monitor_ids: HashSet<String> = HashSet::new();
    let mut discovered: Vec<MonitorInfo> = Vec::with_capacity(targets.len());

    // First pass: build monitor list, enrich generic names via WmiMonitorID, and match WMI brightness by devicePath
    for t in &targets {
        let mut info = MonitorInfo {
            id: t.id.clone(),
            name: t.friendly_name.clone(),
            gdi_device_name: t.gdi_device_name.clone(),
            device_path: t.device_path.clone(),
            h_monitor: t.h_monitor,
            adapter_id: t.adapter_id,
            target_id: t.target_id,
            is_internal: t.is_internal,
            ..Default::default()
        };

        if (info.name == "External Display" || info.name == "Internal Display")
            && !t.device_path.is_empty()
        {
            for wn in &wmi_names {
                if WmiBackend::matches_device_path(&wn.instance_name, &t.device_path)
                    && !wn.friendly_name.is_empty()
                {
                    info.name = wn.friendly_name.clone();
                    break;
                }
            }
        }

        for (i, entry) in wmi_list.iter().enumerate() {
            if !wmi_claimed[i] && WmiBackend::matches_device_path(&entry.instance_name, &t.device_path)
            {
                wmi_claimed[i] = true;
                info.is_internal = true;
                info.backend = BackendType::Wmi;
                info.wmi_instance_name = entry.instance_name.clone();
                info.brightness = entry.current_brightness;
                info.supports_brightness = true;
                wmi_monitor_ids.insert(info.id.clone());
                break;
            }
        }

        discovered.push(info);
    }

    // Second pass: if an internal display wasn't matched by path and an unclaimed WMI entry exists
    for info in &mut discovered {
        if info.is_internal && info.backend == BackendType::None {
            for (i, entry) in wmi_list.iter().enumerate() {
                if !wmi_claimed[i] {
                    wmi_claimed[i] = true;
                    info.backend = BackendType::Wmi;
                    info.wmi_instance_name = entry.instance_name.clone();
                    info.brightness = entry.current_brightness;
                    info.supports_brightness = true;
                    wmi_monitor_ids.insert(info.id.clone());
                    break;
                }
            }
        }
    }

    // Third pass: Twinkle-Tray-style 1-to-1 physical monitor matching + DDC/CI probing (High-Level + VCP 0x10/0x13/0x6B)
    let ddc_probed = ddc.enumerate_and_probe(&targets, &wmi_monitor_ids);
    for info in &mut discovered {
        if info.backend != BackendType::None || info.is_internal {
            continue;
        }
        if let Some(&pct) = ddc_probed.get(&info.id) {
            info.backend = BackendType::DdcCi;
            info.brightness = pct;
            info.supports_brightness = true;
            continue;
        }

        // Fourth pass (external HDR displays without DDC/CI): native Windows SDR White Level via DisplayConfig
        if let Some(sdr_pct) =
            HdrSdrBackend::probe_hdr_active_and_brightness(info.adapter_id, info.target_id)
        {
            info.backend = BackendType::SdrWhiteLevel;
            info.brightness = sdr_pct;
            info.supports_brightness = true;
        }
    }

    *worker_monitors = discovered.clone();
    let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
    shared.monitors_snapshot = discovered;
}

fn perform_write(
    cmd: &BrightnessCommand,
    wmi: &mut WmiBackend,
    ddc: &mut DdcCiBackend,
    shared: &Arc<Mutex<SharedState>>,
    worker_monitors: &mut [MonitorInfo],
    write_fn_for_test: &mut Option<WriteFnForTest>,
) -> bool {
    for m in worker_monitors.iter_mut() {
        if m.id != cmd.monitor_id || !m.supports_brightness {
            continue;
        }

        let written_brightness = clamp_brightness(cmd.target_brightness, 0, 100);
        let ok = if let Some(test_fn) = write_fn_for_test.as_mut() {
            test_fn(m, written_brightness)
        } else {
            match m.backend {
                BackendType::Wmi => wmi.set_brightness(&m.wmi_instance_name, written_brightness),
                BackendType::DdcCi => ddc.set_brightness(&m.id, written_brightness),
                BackendType::SdrWhiteLevel => {
                    HdrSdrBackend::set_brightness(m.adapter_id, m.target_id, written_brightness)
                }
                BackendType::None => false,
            }
        };

        let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
        let is_latest_pending = shared
            .pending_writes
            .get(&m.id)
            .is_some_and(|p| p.seq <= cmd.seq);

        if ok {
            m.brightness = written_brightness;
            for snap in &mut shared.monitors_snapshot {
                if snap.id == m.id {
                    snap.brightness = written_brightness;
                    break;
                }
            }
            if is_latest_pending {
                shared.pending_writes.remove(&m.id);
            }
            return false;
        }

        if is_latest_pending {
            shared.pending_writes.remove(&m.id);
            return true; // Notify UI to reconcile back to actual hardware brightness
        }
        return false;
    }

    // Monitor no longer exists or doesn't support brightness: clear stale pending write if not superseded
    let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
    let is_stale = shared
        .pending_writes
        .get(&cmd.monitor_id)
        .is_some_and(|p| p.seq <= cmd.seq);
    if is_stale {
        shared.pending_writes.remove(&cmd.monitor_id);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;
    use std::time::{Duration, Instant};
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
        RegisterClassExW, TranslateMessage, UnregisterClassW, HWND_MESSAGE, MSG, PM_REMOVE,
        WNDCLASSEXW,
    };

    fn make_test_monitors(internal_pct: i32, ddc_pct: i32, hdr_pct: i32) -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                id: "INTERNAL".into(),
                name: "Laptop Panel".into(),
                is_internal: true,
                backend: BackendType::Wmi,
                brightness: internal_pct,
                supports_brightness: true,
                ..Default::default()
            },
            MonitorInfo {
                id: "EXT_DDC".into(),
                name: "Dell U2723QE".into(),
                is_internal: false,
                backend: BackendType::DdcCi,
                brightness: ddc_pct,
                supports_brightness: true,
                ..Default::default()
            },
            MonitorInfo {
                id: "EXT_HDR".into(),
                name: "LG OLED HDR".into(),
                is_internal: false,
                backend: BackendType::SdrWhiteLevel,
                brightness: hdr_pct,
                supports_brightness: true,
                ..Default::default()
            },
        ]
    }

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn create_test_host_window(class_name: PCWSTR) -> (windows::Win32::Foundation::HMODULE, HWND) {
        unsafe {
            let h_inst = GetModuleHandleW(None).unwrap();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: h_inst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                Default::default(),
                class_name,
                w!(""),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(h_inst.into()),
                None,
            )
            .unwrap();
            (h_inst, hwnd)
        }
    }

    fn wait_for_update_msg(hwnd: HWND, timeout_ms: u64) -> bool {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_APP_MONITORS_UPDATED {
                        return true;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn test_monitor_manager_live_refresh() {
        let class_name = w!("LumaTray_TestMgrHost_Rs");
        let (h_inst, hwnd) = create_test_host_window(class_name);

        let mut mgr = MonitorManager::new();
        mgr.start(hwnd);

        let updated = wait_for_update_msg(hwnd, 5000);
        assert!(updated);
        let snap = mgr.get_monitors_snapshot();
        for m in &snap {
            assert!(!m.id.is_empty());
            assert!(!m.name.is_empty());
        }

        mgr.stop();
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(class_name, Some(h_inst.into()));
        }
    }

    #[test]
    fn test_monitor_manager_worker_write_failure_and_seq_race() {
        let class_name = w!("LumaTray_TestMgrWriteHost_Rs");
        let (h_inst, hwnd) = create_test_host_window(class_name);

        // 1. Hardware write failure (ok == false) reverts pending write and notifies UI via WM_APP_MONITORS_UPDATED
        {
            let allow_write = Arc::new(AtomicBool::new(true));
            let write_calls = Arc::new(std::sync::atomic::AtomicI32::new(0));
            let allow_cb = Arc::clone(&allow_write);
            let calls_cb = Arc::clone(&write_calls);

            let mut mgr = MonitorManager::new();
            mgr.start_with_test_monitors(
                hwnd,
                make_test_monitors(50, 40, 60),
                Box::new(move |_, _| {
                    calls_cb.fetch_add(1, Ordering::SeqCst);
                    allow_cb.load(Ordering::SeqCst)
                }),
            );

            // Successful write updates snapshot cleanly without posting revert notification
            mgr.enqueue_writes(&[BrightnessWriteOp {
                monitor_id: "EXT_DDC".into(),
                target_brightness: 75,
                backend: BackendType::DdcCi,
            }]);
            let deadline = Instant::now() + Duration::from_millis(2000);
            while write_calls.load(Ordering::SeqCst) < 1 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            thread::sleep(Duration::from_millis(30));
            assert_eq!(write_calls.load(Ordering::SeqCst), 1);
            assert_eq!(mgr.get_monitors_snapshot()[1].brightness, 75);
            assert!(!wait_for_update_msg(hwnd, 50));

            // Failing write (ok == false) clears pending write, notifies UI, and reverts snapshot back to 75
            allow_write.store(false, Ordering::SeqCst);
            mgr.enqueue_writes(&[BrightnessWriteOp {
                monitor_id: "EXT_DDC".into(),
                target_brightness: 20,
                backend: BackendType::DdcCi,
            }]);
            assert!(wait_for_update_msg(hwnd, 2000));
            assert_eq!(write_calls.load(Ordering::SeqCst), 2);
            assert_eq!(mgr.get_monitors_snapshot()[1].brightness, 75);

            mgr.stop();
        }

        // 2. Concurrent superseding write (seq race): newer enqueue_writes while slow first write fails
        //    must preserve the newer pending target in get_monitors_snapshot() until the newer write finishes.
        {
            let call_num = Arc::new(std::sync::atomic::AtomicI32::new(0));
            let entered_first = Arc::new(AtomicBool::new(false));
            let release_first = Arc::new(AtomicBool::new(false));

            let call_cb = Arc::clone(&call_num);
            let entered_cb = Arc::clone(&entered_first);
            let release_cb = Arc::clone(&release_first);

            let mut mgr = MonitorManager::new();
            mgr.start_with_test_monitors(
                hwnd,
                make_test_monitors(50, 40, 60),
                Box::new(move |_, target| {
                    let n = call_cb.fetch_add(1, Ordering::SeqCst) + 1;
                    if n == 1 {
                        entered_cb.store(true, Ordering::SeqCst);
                        while !release_cb.load(Ordering::SeqCst) {
                            thread::sleep(Duration::from_millis(5));
                        }
                        return false; // First write (70) fails!
                    }
                    target == 90 // Second write (90) succeeds!
                }),
            );

            mgr.enqueue_writes(&[BrightnessWriteOp {
                monitor_id: "EXT_DDC".into(),
                target_brightness: 70,
                backend: BackendType::DdcCi,
            }]);
            let enter_deadline = Instant::now() + Duration::from_millis(2000);
            while !entered_first.load(Ordering::SeqCst) && Instant::now() < enter_deadline {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(entered_first.load(Ordering::SeqCst));

            // Supersede while first write is in flight
            mgr.enqueue_writes(&[BrightnessWriteOp {
                monitor_id: "EXT_DDC".into(),
                target_brightness: 90,
                backend: BackendType::DdcCi,
            }]);
            release_first.store(true, Ordering::SeqCst);

            let done_deadline = Instant::now() + Duration::from_millis(2000);
            while call_num.load(Ordering::SeqCst) < 2 && Instant::now() < done_deadline {
                thread::sleep(Duration::from_millis(10));
            }
            thread::sleep(Duration::from_millis(30));
            let observed = mgr.get_monitors_snapshot()[1].brightness;
            assert_eq!(call_num.load(Ordering::SeqCst), 2);
            assert_eq!(observed, 90);
            // First write failure was superseded so it must NOT have posted a spurious revert notification
            assert!(!wait_for_update_msg(hwnd, 50));

            mgr.stop();
        }

        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(class_name, Some(h_inst.into()));
        }
    }
}
