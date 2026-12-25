//! Pure display domain logic (coalescing write queue, topology/backend rules).

pub mod coalescing_queue;
pub mod rules;

pub use coalescing_queue::{BrightnessCommand, CoalescingQueue};
pub use rules::{
    DeviceEntryCandidate, MatchedMonitorBinding, PhysicalMonitorCandidate, TargetCandidate,
    candidate_brightness_vcp_codes, extract_model_id, hdr_nits_to_percent, hdr_percent_to_nits,
    is_invalid_handle_ddc_error, is_transient_ddc_error, match_physical_monitors,
    matches_device_path, normalize_device_key, normalize_pnp_segment, scale_from_percent,
    scale_to_percent, should_prefer_low_level_vcp,
};
