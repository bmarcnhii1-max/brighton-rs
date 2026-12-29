//! Platform device models ported from `engine/platform/*.swift`.

pub mod device;
pub mod dma;
pub mod lis331dlh_accelerometer;
pub mod multitouch_n1;
pub mod s5l8922x_clcd;
pub mod s5l8922x_cpu_power;
pub mod s5l8922x_dart;
pub mod s5l8922x_scaler;
pub mod s5l8922x_sha1;
pub mod s5l8930x_cdma;
pub mod s5l8930x_dart;
pub mod s5l8930x_display;
pub mod s5l8930x_dsim;
pub mod s5l8930x_gpio;
pub mod s5l8930x_i2c;
pub mod s5l8930x_i2s;
pub mod s5l8930x_iop;
pub mod s5l8930x_platform;
pub mod s5l8930x_power_manager;
pub mod s5l8930x_spi;
pub mod s5l8930x_swi;
pub mod s5l8930x_uart;
pub mod shared;
pub mod sst25vf080b_flash;

pub use device::{BrightonDevice, ButtonPins, SoC, TouchPins, KERNEL_VIRTUAL_BASE, RAM_PHYSICAL_BASE, RAM_SIZE};
pub use dma::DMAEndpoint;
pub use lis331dlh_accelerometer::LIS331DLHAccelerometer;
pub use multitouch_n1::{MultitouchN1, Phase};
pub use s5l8922x_clcd::S5L8922XCLCD;
pub use s5l8922x_cpu_power::{ArmV7CpuPower, S5L8922XCPUPower};
pub use s5l8922x_dart::S5L8922XDART;
pub use s5l8922x_scaler::S5L8922XScaler;
pub use s5l8922x_sha1::S5L8922XSHA1;
pub use s5l8930x_cdma::{AESContexts, S5L8930XCDMA};
pub use s5l8930x_dart::S5L8930XDART;
pub use s5l8930x_display::{S5L8930XCLCD, S5L8930XDisplayPipe};
pub use s5l8930x_dsim::S5L8930XDSIM;
pub use s5l8930x_gpio::{Pin, S5L8930XGPIO};
pub use s5l8930x_i2c::{
    I2CDevice, I2CRegisterFile, S5L8930XI2C, CD3282Mikey, CS42L59Codec, CS42L61Codec, D1815PMU,
    TCA6408GPIO,
};
pub use s5l8930x_i2s::S5L8930XI2S;
pub use s5l8930x_iop::S5L8930XIOP;
pub use s5l8930x_platform::{
    PlatformCpu, PlatformTimer, S5L8930XPlatform,
};
pub use s5l8930x_power_manager::S5L8930XPowerManager;
pub use s5l8930x_spi::{SPISlave, S5L8930XSPI};
pub use s5l8930x_swi::S5L8930XSWI;
pub use s5l8930x_uart::{SerialLink, S5L8930XUART};
pub use shared::{RefCellMMIO, SharedMMIO, SharedMMIODevice, SharedMemory, SharedMemoryBus};
pub use sst25vf080b_flash::SST25VF080BFlash;
