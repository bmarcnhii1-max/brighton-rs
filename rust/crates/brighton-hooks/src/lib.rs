//! Guest hooks (iOS calls, page cache, wifi/audio/haptics/lifecycle) ported
//! from `engine/hooks/**` and the hook-relevant session helpers.

pub mod accommodations;
pub mod audio_buffer;
pub mod context;
pub mod cydia_lifecycle;
pub mod desktop_link;
pub mod ios5_wifi;
pub mod ios_audio;
pub mod ios_call;
pub mod ios_haptics;
pub mod ios_launches;
pub mod ios_symbols;
pub mod ios_wifi;
pub mod kernel_acceleration;
pub mod page_cache;
pub mod wifi_bridge;

pub use accommodations::IOSAccommodations;
pub use audio_buffer::{AudioRead, BrightonAudioBuffer};
pub use context::{Access, Cpsr, GuestMemory, HookContext, Registers};
pub use cydia_lifecycle::BrightonCydiaLifecycle;
pub use desktop_link::BrightonDesktopLink;
pub use ios5_wifi::{BrightonIOS5WiFi, Entry, ENTRIES};
pub use ios_audio::{AudioDevice, BrightonIOSAudio};
pub use ios_call::{BrightonIOSCall, Completion, RETURN_ADDRESS};
pub use ios_haptics::{BrightonIOSHaptics, BrightonVibration, VibrationError};
pub use ios_launches::{BrightonIOSLaunches, Launch};
pub use ios_symbols::BrightonIOSSymbols;
pub use ios_wifi::BrightonIOSWiFi;
pub use kernel_acceleration::{KernelAcceleration, SnippetRegistry};
pub use page_cache::IOSPageCache;
pub use wifi_bridge::BrightonWiFiBridge;
