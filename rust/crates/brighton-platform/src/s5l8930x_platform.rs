//! Ported from `engine/platform/S5L8930XPlatform.swift`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brighton_input::InputEvent;
use brighton_interrupts::PL192InterruptController;
use brighton_memory::{MemoryBus, MMIORegion, MMIODevice};
use brighton_timers::{
    S5L8930XTimer, S5L8930XWatchdog, TIMER_INTERRUPT_LINE, TIMER_WINDOW_LENGTH,
    TIMER_WINDOW_OFFSET_IN_PMGR, WATCHDOG_WINDOW_LENGTH, WATCHDOG_WINDOW_OFFSET_IN_PMGR,
};

use crate::device::{BrightonDevice, SoC, RAM_PHYSICAL_BASE};
use crate::lis331dlh_accelerometer::LIS331DLHAccelerometer;
use crate::multitouch_n1::{MultitouchN1, Phase};
use crate::s5l8922x_clcd::S5L8922XCLCD;
use crate::s5l8922x_dart::S5L8922XDART;
use crate::s5l8922x_scaler::S5L8922XScaler;
use crate::s5l8922x_sha1::S5L8922XSHA1;
use crate::s5l8930x_cdma::S5L8930XCDMA;
use crate::s5l8930x_dart::S5L8930XDART;
use crate::s5l8930x_display::{S5L8930XCLCD, S5L8930XDisplayPipe};
use crate::s5l8930x_dsim::S5L8930XDSIM;
use crate::s5l8930x_gpio::S5L8930XGPIO;
use crate::s5l8930x_i2c::{
    I2CDevice, S5L8930XI2C, CD3282Mikey, CS42L59Codec, CS42L61Codec, D1815PMU, TCA6408GPIO,
};
use crate::s5l8930x_i2s::S5L8930XI2S;
use crate::s5l8930x_iop::S5L8930XIOP;
use crate::s5l8930x_power_manager::S5L8930XPowerManager;
use crate::s5l8930x_spi::{SPISlave, S5L8930XSPI};
use crate::s5l8930x_swi::S5L8930XSWI;
use crate::s5l8930x_uart::S5L8930XUART;
use crate::sst25vf080b_flash::SST25VF080BFlash;
use crate::shared::{RefCellMMIO, SharedMMIO, SharedMemory};

/// The CPU-facing part of the platform.
pub trait PlatformCpu {
    fn virtual_time(&self) -> u64;
    fn irq_asserted(&self) -> bool;
    fn fiq_asserted(&self) -> bool;
    fn next_device_event_at(&self) -> u64;
    fn set_irq_asserted(&self, asserted: bool);
    fn set_fiq_asserted(&self, asserted: bool);
    fn set_next_device_event_at(&self, virtual_time: u64);
    fn memory(&self) -> SharedMemory;
}

/// The S5L8930X system timer wrapped so that deadline changes mirror into a
/// shared cell and reschedule the platform's next event without borrowing the
/// timer from inside its own callback.
pub struct PlatformTimer {
    inner: S5L8930XTimer,
    deadline: Rc<Cell<Option<u64>>>,
    reschedule: Rc<dyn Fn()>,
}

impl PlatformTimer {
    fn new(
        control_offset: u32,
        current_tick: impl FnMut() -> u64 + 'static,
        set_interrupt_line: impl FnMut(bool) + 'static,
        deadline: Rc<Cell<Option<u64>>>,
        reschedule: Rc<dyn Fn()>,
    ) -> Self {
        let inner = S5L8930XTimer::new(
            control_offset,
            current_tick,
            || {},
            set_interrupt_line,
        );
        Self {
            inner,
            deadline,
            reschedule,
        }
    }

    fn sync(&mut self) {
        self.deadline.set(self.inner.event_deadline_tick());
        (self.reschedule)();
    }

    pub fn event_deadline_tick(&self) -> Option<u64> {
        self.deadline.get()
    }

    pub fn read_register(&mut self, offset: u32) -> u32 {
        self.inner.read_register(offset)
    }

    pub fn write_register(&mut self, value: u32, offset: u32) {
        self.inner.write_register(value, offset);
        self.sync();
    }

    pub fn advance(&mut self, now: u64) {
        self.inner.advance(now);
        self.sync();
    }
}

impl MMIODevice for PlatformTimer {
    fn read_register(&mut self, offset: u32) -> u32 {
        PlatformTimer::read_register(self, offset)
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        PlatformTimer::write_register(self, value, offset);
    }
}

#[derive(Clone)]
struct Timing {
    frame_period: Rc<Cell<u64>>,
    next_frame_tick: Rc<Cell<u64>>,
    next_touch_tick: Rc<Cell<u64>>,
}

impl Timing {
    fn new() -> Self {
        Self {
            frame_period: Rc::new(Cell::new(S5L8930XPlatform::FRAME_TICKS)),
            next_frame_tick: Rc::new(Cell::new(S5L8930XPlatform::FRAME_TICKS)),
            next_touch_tick: Rc::new(Cell::new(S5L8930XPlatform::FRAME_TICKS)),
        }
    }
}

pub struct S5L8930XPlatform {
    cpu: Rc<dyn PlatformCpu>,
    pub device: BrightonDevice,
    pub interrupt_controller: Rc<RefCell<PL192InterruptController>>,
    pub timer: Rc<RefCell<PlatformTimer>>,
    pub power_manager: Rc<RefCell<S5L8930XPowerManager>>,
    pub watchdog: Rc<RefCell<S5L8930XWatchdog>>,
    pub iop: Rc<RefCell<S5L8930XIOP>>,
    pub swi: Rc<RefCell<S5L8930XSWI>>,
    pub cdma: Rc<RefCell<S5L8930XCDMA>>,
    pub i2c0: Rc<RefCell<S5L8930XI2C>>,
    pub i2c2: Rc<RefCell<S5L8930XI2C>>,
    pub accelerometer: Rc<RefCell<LIS331DLHAccelerometer>>,
    pub pmu: Rc<RefCell<D1815PMU>>,
    pub audio_codec: Rc<RefCell<dyn I2CDevice>>,
    pub gpio_expander: Option<Rc<RefCell<TCA6408GPIO>>>,
    pub headset_controller: Option<Rc<RefCell<CD3282Mikey>>>,
    pub i2s0: Rc<S5L8930XI2S>,
    pub dart2: Rc<RefCell<S5L8930XDART>>,
    pub display_pipe: Rc<RefCell<S5L8930XDisplayPipe>>,
    pub clcd: Rc<RefCell<S5L8930XCLCD>>,
    pub m2_clcd: Option<Rc<RefCell<S5L8922XCLCD>>>,
    pub m2_scaler: Option<Rc<RefCell<S5L8922XScaler>>>,
    pub h2p_dart: Option<Rc<RefCell<S5L8922XDART>>>,
    pub h2p_dart1: Option<Rc<RefCell<S5L8922XDART>>>,
    pub sha1: Option<Rc<S5L8922XSHA1>>,
    pub dsim: Rc<RefCell<S5L8930XDSIM>>,
    pub gpio: Rc<S5L8930XGPIO>,
    pub spi1: Rc<S5L8930XSPI>,
    pub touch: Rc<RefCell<MultitouchN1>>,
    pub spi0: Option<Rc<S5L8930XSPI>>,
    pub nor_flash: Option<Rc<RefCell<SST25VF080BFlash>>>,
    pub network_uart: Rc<RefCell<S5L8930XUART>>,
    timing: Timing,
    reschedule: Rc<dyn Fn()>,
}

impl S5L8930XPlatform {
    pub const INSTRUCTIONS_PER_TIMEBASE_TICK: u64 = 16;
    pub const PMGR_BASE: u32 = 0x3F10_0000;
    pub const VIC_BASE: u32 = 0x3F20_0000;
    pub const IOP_BASE: u32 = 0x0630_0000;
    pub const SWI_BASE: u32 = 0x3F60_0000;
    pub const I2C0_BASE: u32 = 0x0320_0000;
    pub const I2C2_BASE: u32 = 0x0340_0000;
    pub const I2C0_INTERRUPT_LINE: usize = 0x13;
    pub const I2S0_BASE: u32 = 0x0450_0400;
    pub const DART2_BASE: u32 = 0x09D0_0000;
    pub const DISPLAY_PIPE_BASE: u32 = 0x0900_0000;
    pub const CLCD_BASE: u32 = 0x0920_0000;
    pub const DSIM_BASE: u32 = 0x0950_0000;
    pub const GPIO_BASE: u32 = 0x3FA0_0000;
    pub const GPIO_INTERRUPT_LINE: usize = 0x74;
    pub const SPI0_BASE: u32 = 0x0200_0000;
    pub const SPI0_INTERRUPT_LINE: usize = 0x1D;
    pub const SPI1_BASE: u32 = 0x0210_0000;
    pub const SPI1_INTERRUPT_LINE: usize = 0x1E;
    pub const NOR_CHIP_SELECT_PIN: usize = 45;
    pub const DISPLAY_PIPE_INTERRUPT_LINE: usize = 0x2A;
    pub const CLCD_INTERRUPT_LINE: usize = 0x29;
    pub const FRAME_TICKS: u64 = 400_000;
    pub const I2C2_INTERRUPT_LINE: usize = 0x15;
    const ALIAS_BIT: u32 = 0x8000_0000;

    pub fn uart_base(index: usize) -> u32 {
        0x0250_0000 + ((index as u32) << 20)
    }

    pub fn uart_interrupt_line(index: usize) -> usize {
        0x16 + index
    }
}

impl S5L8930XPlatform {
    pub fn new(
        cpu: Rc<dyn PlatformCpu>,
        device: BrightonDevice,
        nor_contents: Option<&[u8]>,
    ) -> Self {
        let timing = Timing::new();
        let timer_deadline: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
        let timer_fiq = Rc::new(Cell::new(false));
        let controller_fiq = Rc::new(Cell::new(false));
        let soc = device.soc();

        let i2s0 = Rc::new(S5L8930XI2S::new(soc == SoC::S5L8922));

        let reschedule: Rc<dyn Fn()> = {
            let cpu = cpu.clone();
            let timing = timing.clone();
            let i2s0 = i2s0.clone();
            let timer_deadline = timer_deadline.clone();
            Rc::new(move || {
                let deadline = timer_deadline
                    .get()
                    .unwrap_or(u64::MAX)
                    .min(timing.next_frame_tick.get())
                    .min(timing.next_touch_tick.get())
                    .min(i2s0.event_deadline_tick().unwrap_or(u64::MAX));
                cpu.set_next_device_event_at(
                    deadline.wrapping_mul(Self::INSTRUCTIONS_PER_TIMEBASE_TICK),
                );
            })
        };

        let interrupt_controller = {
            let cpu = cpu.clone();
            let controller_fiq = controller_fiq.clone();
            let timer_fiq = timer_fiq.clone();
            Rc::new(RefCell::new(PL192InterruptController::new(move |irq, fiq| {
                cpu.set_irq_asserted(irq);
                controller_fiq.set(fiq);
                cpu.set_fiq_asserted(timer_fiq.get() || fiq);
            })))
        };

        let timer = {
            let cpu_tick = cpu.clone();
            let cpu_line = cpu.clone();
            let ic = interrupt_controller.clone();
            let timer_fiq = timer_fiq.clone();
            let controller_fiq = controller_fiq.clone();
            let deadline = timer_deadline.clone();
            let reschedule = reschedule.clone();
            let control_offset = if soc == SoC::S5L8922 { 0x20 } else { 0x10 };
            Rc::new(RefCell::new(PlatformTimer::new(
                control_offset,
                move || cpu_tick.virtual_time() / Self::INSTRUCTIONS_PER_TIMEBASE_TICK,
                move |asserted| {
                    if soc == SoC::S5L8922 {
                        timer_fiq.set(asserted);
                        cpu_line.set_fiq_asserted(asserted || controller_fiq.get());
                    } else {
                        ic.borrow_mut().set_line(TIMER_INTERRUPT_LINE, asserted);
                    }
                },
                deadline,
                reschedule,
            )))
        };

        let power_manager = Rc::new(RefCell::new(S5L8930XPowerManager::new()));
        let watchdog = Rc::new(RefCell::new(S5L8930XWatchdog::new()));
        let iop = Rc::new(RefCell::new(S5L8930XIOP::new()));
        let swi = Rc::new(RefCell::new(S5L8930XSWI::new()));

        let cdma = {
            let ic = interrupt_controller.clone();
            Rc::new(RefCell::new(S5L8930XCDMA::new(
                cpu.memory(),
                move |line, asserted| {
                    let mapped = if soc == SoC::S5L8922 {
                        line.wrapping_sub(6)
                    } else {
                        line
                    };
                    ic.borrow_mut().set_line(mapped, asserted);
                },
            )))
        };

        let i2c0 = Rc::new(RefCell::new(S5L8930XI2C::new({
            let ic = interrupt_controller.clone();
            move |asserted| {
                ic.borrow_mut()
                    .set_line(Self::I2C0_INTERRUPT_LINE, asserted);
            }
        })));
        let i2c2 = Rc::new(RefCell::new(S5L8930XI2C::new({
            let ic = interrupt_controller.clone();
            move |asserted| {
                let line = if soc == SoC::S5L8922 {
                    0x11
                } else {
                    Self::I2C2_INTERRUPT_LINE
                };
                ic.borrow_mut().set_line(line, asserted);
            }
        })));

        let accelerometer = Rc::new(RefCell::new(LIS331DLHAccelerometer::new(device)));
        let pmu = Rc::new(RefCell::new(D1815PMU::new()));
        i2c2.borrow_mut()
            .attach_shared(&accelerometer, LIS331DLHAccelerometer::ADDRESS);
        i2c0.borrow_mut().attach_shared(&pmu, D1815PMU::ADDRESS);

        let audio_codec: Rc<RefCell<dyn I2CDevice>> = if device == BrightonDevice::IPad1 {
            let codec = Rc::new(RefCell::new(CS42L61Codec::new()));
            i2c0.borrow_mut()
                .attach_shared(&codec, CS42L59Codec::ADDRESS);
            codec
        } else {
            let codec = Rc::new(RefCell::new(CS42L59Codec::new()));
            i2c0.borrow_mut()
                .attach_shared(&codec, CS42L59Codec::ADDRESS);
            codec
        };

        let headset_controller = if device == BrightonDevice::IPad1 || soc == SoC::S5L8922 {
            Some(Rc::new(RefCell::new(CD3282Mikey::new())))
        } else {
            None
        };
        if let Some(headset) = &headset_controller {
            let address = if soc == SoC::S5L8922 {
                0x3A
            } else {
                CD3282Mikey::ADDRESS
            };
            i2c0.borrow_mut().attach_shared(headset, address);
        }

        let display_pipe = Rc::new(RefCell::new(S5L8930XDisplayPipe::new({
            let ic = interrupt_controller.clone();
            move |asserted| {
                ic.borrow_mut()
                    .set_line(Self::DISPLAY_PIPE_INTERRUPT_LINE, asserted);
            }
        })));
        let clcd = Rc::new(RefCell::new(S5L8930XCLCD::new({
            let ic = interrupt_controller.clone();
            move |asserted| {
                ic.borrow_mut()
                    .set_line(Self::CLCD_INTERRUPT_LINE, asserted);
            }
        })));

        let m2_clcd = if soc == SoC::S5L8922 {
            let ic = interrupt_controller.clone();
            Some(Rc::new(RefCell::new(S5L8922XCLCD::new(move |asserted| {
                ic.borrow_mut().set_line(0x25, asserted);
            }))))
        } else {
            None
        };
        let m2_scaler = if soc == SoC::S5L8922 {
            Some(Rc::new(RefCell::new(S5L8922XScaler::new())))
        } else {
            None
        };
        let h2p_dart = if soc == SoC::S5L8922 {
            Some(Rc::new(RefCell::new(S5L8922XDART::new())))
        } else {
            None
        };
        let h2p_dart1 = if soc == SoC::S5L8922 {
            Some(Rc::new(RefCell::new(S5L8922XDART::new())))
        } else {
            None
        };
        let sha1 = if soc == SoC::S5L8922 {
            Some(Rc::new(S5L8922XSHA1::new()))
        } else {
            None
        };
        let dsim = Rc::new(RefCell::new(S5L8930XDSIM::new()));

        let touch = Rc::new(RefCell::new(MultitouchN1::new(device)));
        let nor_flash = if device.has_nor_flash() {
            Some(Rc::new(RefCell::new(SST25VF080BFlash::new(nor_contents))))
        } else {
            None
        };
        let gpio_expander = if device == BrightonDevice::IPad1 {
            Some(Rc::new(RefCell::new(TCA6408GPIO::new(0xFF))))
        } else {
            None
        };

        let buttons = device.button_pins();
        let touch_pins = device.touch_pins();
        let gpio = Rc::new(S5L8930XGPIO::new_with_pins(
            &[
                buttons.menu,
                buttons.hold,
                buttons.up,
                buttons.down,
                touch_pins.interrupt,
            ],
            soc == SoC::S5L8922,
            {
                let ic = interrupt_controller.clone();
                move |asserted| {
                    let line = if soc == SoC::S5L8922 {
                        0x5E
                    } else {
                        Self::GPIO_INTERRUPT_LINE
                    };
                    ic.borrow_mut().set_line(line, asserted);
                }
            },
        ));

        if let Some(expander) = &gpio_expander {
            let gpio_weak = Rc::downgrade(&gpio);
            expander.borrow_mut().set_interrupt_line = Some(Box::new(move |asserted| {
                if let Some(gpio) = gpio_weak.upgrade() {
                    gpio.set_input_level(!asserted, TCA6408GPIO::INTERRUPT_PIN);
                }
            }));
            gpio.set_input_level(true, TCA6408GPIO::INTERRUPT_PIN);
            i2c0.borrow_mut()
                .attach_shared(expander, TCA6408GPIO::ADDRESS);
        }

        let spi1 = Rc::new(S5L8930XSPI::new({
            let ic = interrupt_controller.clone();
            move |asserted| {
                let line = if soc == SoC::S5L8922 {
                    0x1C
                } else {
                    Self::SPI1_INTERRUPT_LINE
                };
                ic.borrow_mut().set_line(line, asserted);
            }
        }));
        spi1.set_slave(touch.clone());

        let spi0 = if let Some(flash) = &nor_flash {
            let bus = Rc::new(S5L8930XSPI::new({
                let ic = interrupt_controller.clone();
                move |asserted| {
                    ic.borrow_mut()
                        .set_line(Self::SPI0_INTERRUPT_LINE, asserted);
                }
            }));
            bus.set_slave(flash.clone());
            Some(bus)
        } else {
            None
        };

        let network_uart = Rc::new(RefCell::new(S5L8930XUART::new({
            let ic = interrupt_controller.clone();
            move |asserted| {
                let line = if soc == SoC::S5L8922 {
                    0x18
                } else {
                    Self::uart_interrupt_line(device.network_uart())
                };
                ic.borrow_mut().set_line(line, asserted);
            }
        })));

        {
            let mut cdma = cdma.borrow_mut();
            cdma.attach(&spi1, Self::SPI1_BASE + S5L8930XSPI::TRANSMIT_DATA);
            cdma.attach(&spi1, Self::SPI1_BASE + S5L8930XSPI::RECEIVE_DATA);
            if let Some(sha1) = &sha1 {
                cdma.attach(sha1, S5L8922XSHA1::BASE + S5L8922XSHA1::FIFO);
            }
            let i2s_register = if soc == SoC::S5L8922 {
                0x0450_0000
            } else {
                Self::I2S0_BASE + S5L8930XI2S::TRANSMIT_DATA
            };
            cdma.attach(&i2s0, i2s_register);
        }

        {
            let cdma_weak = Rc::downgrade(&cdma);
            spi1.set_dma_request(move || {
                if let Some(cdma) = cdma_weak.upgrade() {
                    if let Ok(mut cdma) = cdma.try_borrow_mut() {
                        cdma.pump_peripherals();
                    }
                }
            });
        }

        i2s0.set_current_tick({
            let cpu = cpu.clone();
            move || cpu.virtual_time() / Self::INSTRUCTIONS_PER_TIMEBASE_TICK
        });
        {
            let cdma_weak = Rc::downgrade(&cdma);
            i2s0.set_dma_request(move || {
                if let Some(cdma) = cdma_weak.upgrade() {
                    if let Ok(mut cdma) = cdma.try_borrow_mut() {
                        cdma.pump_peripherals();
                    }
                }
            });
        }
        i2s0.set_schedule_changed({
            let reschedule = reschedule.clone();
            move || reschedule()
        });

        {
            let gpio_weak = Rc::downgrade(&gpio);
            let touch_interrupt = touch_pins.interrupt;
            touch.borrow_mut().set_attention = Some(Box::new(move |asserted| {
                if let Some(gpio) = gpio_weak.upgrade() {
                    gpio.set_input_level(!asserted, touch_interrupt);
                }
            }));
        }
        {
            let touch_weak = Rc::downgrade(&touch);
            let flash_weak = nor_flash.as_ref().map(Rc::downgrade);
            let reset_pin = touch_pins.reset;
            let select_pin = touch_pins.select;
            gpio.set_on_output_changed(move |pin, level| {
                if pin == select_pin {
                    if let Some(touch) = touch_weak.upgrade() {
                        touch.borrow_mut().chip_select_changed(!level);
                    }
                }
                if pin == Self::NOR_CHIP_SELECT_PIN {
                    if let Some(flash) = flash_weak.as_ref().and_then(|weak| weak.upgrade()) {
                        flash.borrow_mut().chip_select_changed(!level);
                    }
                }
                if pin == reset_pin {
                    if let Some(touch) = touch_weak.upgrade() {
                        touch.borrow_mut().reset();
                    }
                }
            });
        }
        {
            let touch_weak = Rc::downgrade(&touch);
            let reset_pin = touch_pins.reset;
            gpio.set_on_output_enabled_changed(move |pin, _| {
                if pin == reset_pin {
                    if let Some(touch) = touch_weak.upgrade() {
                        touch.borrow_mut().reset();
                    }
                }
            });
        }

        Self {
            cpu,
            device,
            interrupt_controller,
            timer,
            power_manager,
            watchdog,
            iop,
            swi,
            cdma,
            i2c0,
            i2c2,
            accelerometer,
            pmu,
            audio_codec,
            gpio_expander,
            headset_controller,
            i2s0,
            dart2: Rc::new(RefCell::new(S5L8930XDART::new())),
            display_pipe,
            clcd,
            m2_clcd,
            m2_scaler,
            h2p_dart,
            h2p_dart1,
            sha1,
            dsim,
            gpio,
            spi1,
            touch,
            spi0,
            nor_flash,
            network_uart,
            timing,
            reschedule,
        }
    }

    pub fn new_default(cpu: Rc<dyn PlatformCpu>) -> Self {
        Self::new(cpu, BrightonDevice::IPodTouch4, None)
    }

    pub fn set_frame_rate(&self, rate: i32) {
        assert!(
            rate == 15 || rate == 30 || rate == 60,
            "display frame rate must be 15, 30 or 60"
        );
        let period = 24_000_000u64 / rate as u64;
        if period == self.timing.frame_period.get() {
            return;
        }
        self.timing.frame_period.set(period);
        let tick = self.cpu.virtual_time() / Self::INSTRUCTIONS_PER_TIMEBASE_TICK;
        self.timing
            .next_frame_tick
            .set((tick / period + 1) * period);
        (self.reschedule)();
    }

    /// Delivers user input to the hardware it belongs to. The buttons are
    /// active low: pressing one pulls its pin to 0.
    pub fn handle(&self, event: InputEvent) {
        let buttons = self.device.button_pins();
        match event {
            InputEvent::HomeButton { pressed } => {
                self.gpio.set_input_level(!pressed, buttons.menu);
            }
            InputEvent::PowerButton { pressed } => {
                self.gpio.set_input_level(!pressed, buttons.hold);
            }
            InputEvent::VolumeUp { pressed } => {
                self.gpio.set_input_level(!pressed, buttons.up);
            }
            InputEvent::VolumeDown { pressed } => {
                self.gpio.set_input_level(!pressed, buttons.down);
            }
            InputEvent::TouchBegan(point) => self.touch_event(Phase::Began, point),
            InputEvent::TouchMoved(point) => self.touch_event(Phase::Moved, point),
            InputEvent::TouchEnded(point) => self.touch_event(Phase::Ended, point),
        }
    }

    fn milliseconds(&self) -> u32 {
        (self.cpu.virtual_time() / Self::INSTRUCTIONS_PER_TIMEBASE_TICK / 24_000) as u32
    }

    fn touch_event(&self, phase: Phase, point: brighton_input::TouchPoint) {
        let x = point.x / f64::from(self.device.panel_width());
        let y = point.y / f64::from(self.device.panel_height());
        self.touch
            .borrow_mut()
            .touch(phase, x, y, self.milliseconds());
    }

    pub fn device_event_due(&self, virtual_time: u64) {
        let tick = virtual_time / Self::INSTRUCTIONS_PER_TIMEBASE_TICK;
        self.timer.borrow_mut().advance(tick);
        self.i2s0.advance(tick);
        if tick >= self.timing.next_frame_tick.get() {
            if let Some(m2_clcd) = &self.m2_clcd {
                m2_clcd.borrow_mut().frame_ended();
            } else {
                self.display_pipe.borrow_mut().frame_ended();
                self.clcd.borrow_mut().frame_ended();
            }
            let period = self.timing.frame_period.get();
            self.timing
                .next_frame_tick
                .set((tick / period + 1) * period);
        }
        if tick >= self.timing.next_touch_tick.get() {
            let milliseconds = self.milliseconds();
            self.touch.borrow_mut().scan(milliseconds);
            self.timing
                .next_touch_tick
                .set((tick / Self::FRAME_TICKS + 1) * Self::FRAME_TICKS);
        }
        (self.reschedule)();
    }

    pub fn next_device_event_at(&self) -> u64 {
        self.cpu.next_device_event_at()
    }

    fn add_window<D: MMIODevice + 'static>(
        regions: &mut Vec<Box<dyn MemoryBus>>,
        make: impl Fn() -> D,
        base: u32,
        length: u32,
    ) {
        regions.push(Box::new(MMIORegion::new(make(), base, length)));
        regions.push(Box::new(MMIORegion::new(
            make(),
            base | Self::ALIAS_BIT,
            length,
        )));
    }

    /// The MMIO regions to put on the bus, ahead of the generic peripheral
    /// backing for the same addresses.
    pub fn regions(&self) -> Vec<Box<dyn MemoryBus>> {
        let mut regions: Vec<Box<dyn MemoryBus>> = Vec::new();
        let soc = self.device.soc();

        {
            let timer = self.timer.clone();
            let base = Self::PMGR_BASE
                + if soc == SoC::S5L8922 {
                    0x200
                } else {
                    TIMER_WINDOW_OFFSET_IN_PMGR
                };
            let length = if soc == SoC::S5L8922 {
                0x24
            } else {
                TIMER_WINDOW_LENGTH
            };
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(timer.clone()),
                base,
                length,
            );
        }
        {
            let watchdog = self.watchdog.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(watchdog.clone()),
                Self::PMGR_BASE + WATCHDOG_WINDOW_OFFSET_IN_PMGR,
                WATCHDOG_WINDOW_LENGTH,
            );
        }
        {
            let power_manager = self.power_manager.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(power_manager.clone()),
                Self::PMGR_BASE,
                S5L8930XPowerManager::WINDOW_LENGTH,
            );
        }
        {
            let controller = self.interrupt_controller.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(controller.clone()),
                Self::VIC_BASE,
                brighton_interrupts::WINDOW_LENGTH,
            );
        }
        {
            let iop = self.iop.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(iop.clone()),
                Self::IOP_BASE,
                S5L8930XIOP::WINDOW_LENGTH,
            );
        }
        {
            let swi = self.swi.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(swi.clone()),
                if soc == SoC::S5L8922 {
                    0x0910_0000
                } else {
                    Self::SWI_BASE
                },
                S5L8930XSWI::WINDOW_LENGTH,
            );
        }
        {
            let cdma = self.cdma.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(cdma.clone()),
                S5L8930XCDMA::CHANNELS_BASE,
                S5L8930XCDMA::CHANNELS_LENGTH,
            );
        }
        {
            let aes = self.cdma.borrow().aes.clone();
            Self::add_window(
                &mut regions,
                || aes.clone(),
                S5L8930XCDMA::AES_BASE,
                S5L8930XCDMA::AES_LENGTH,
            );
        }
        {
            let i2c0 = self.i2c0.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(i2c0.clone()),
                Self::I2C0_BASE,
                S5L8930XI2C::WINDOW_LENGTH,
            );
        }
        {
            let i2c2 = self.i2c2.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(i2c2.clone()),
                Self::I2C2_BASE,
                S5L8930XI2C::WINDOW_LENGTH,
            );
        }
        {
            let i2s0 = self.i2s0.clone();
            Self::add_window(
                &mut regions,
                || SharedMMIO::new(i2s0.clone()),
                Self::I2S0_BASE,
                S5L8930XI2S::WINDOW_LENGTH,
            );
        }
        if self.m2_clcd.is_none() {
            {
                let dart2 = self.dart2.clone();
                Self::add_window(
                    &mut regions,
                    || RefCellMMIO::new(dart2.clone()),
                    Self::DART2_BASE,
                    S5L8930XDART::WINDOW_LENGTH,
                );
            }
            {
                let pipe = self.display_pipe.clone();
                Self::add_window(
                    &mut regions,
                    || RefCellMMIO::new(pipe.clone()),
                    Self::DISPLAY_PIPE_BASE,
                    S5L8930XDisplayPipe::WINDOW_LENGTH,
                );
            }
            {
                let clcd = self.clcd.clone();
                Self::add_window(
                    &mut regions,
                    || RefCellMMIO::new(clcd.clone()),
                    Self::CLCD_BASE,
                    S5L8930XCLCD::WINDOW_LENGTH,
                );
            }
        }
        {
            let dsim = self.dsim.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(dsim.clone()),
                if soc == SoC::S5L8922 {
                    0x0900_0000
                } else {
                    Self::DSIM_BASE
                },
                S5L8930XDSIM::WINDOW_LENGTH,
            );
        }
        {
            let gpio = self.gpio.clone();
            Self::add_window(
                &mut regions,
                || SharedMMIO::new(gpio.clone()),
                if soc == SoC::S5L8922 {
                    0x0300_0000
                } else {
                    Self::GPIO_BASE
                },
                S5L8930XGPIO::WINDOW_LENGTH,
            );
        }
        {
            let spi1 = self.spi1.clone();
            Self::add_window(
                &mut regions,
                || SharedMMIO::new(spi1.clone()),
                Self::SPI1_BASE,
                S5L8930XSPI::WINDOW_LENGTH,
            );
        }
        {
            let uart = self.network_uart.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(uart.clone()),
                Self::uart_base(self.device.network_uart()),
                S5L8930XUART::WINDOW_LENGTH,
            );
        }
        if let Some(clcd) = &self.m2_clcd {
            let clcd = clcd.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(clcd.clone()),
                S5L8922XCLCD::BASE,
                S5L8922XCLCD::WINDOW_LENGTH,
            );
        }
        if let Some(sha1) = &self.sha1 {
            let sha1 = sha1.clone();
            Self::add_window(
                &mut regions,
                || SharedMMIO::new(sha1.clone()),
                S5L8922XSHA1::BASE,
                S5L8922XSHA1::WINDOW_LENGTH,
            );
        }
        if let Some(dart) = &self.h2p_dart {
            let dart = dart.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(dart.clone()),
                S5L8922XDART::BASE,
                S5L8922XDART::WINDOW_LENGTH,
            );
        }
        if let Some(dart1) = &self.h2p_dart1 {
            let dart1 = dart1.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(dart1.clone()),
                S5L8922XDART::BASE + 0x10_0000,
                S5L8922XDART::WINDOW_LENGTH,
            );
        }
        if let Some(scaler) = &self.m2_scaler {
            let scaler = scaler.clone();
            Self::add_window(
                &mut regions,
                || RefCellMMIO::new(scaler.clone()),
                S5L8922XScaler::BASE,
                S5L8922XScaler::WINDOW_LENGTH,
            );
        }
        if let Some(spi0) = &self.spi0 {
            let spi0 = spi0.clone();
            Self::add_window(
                &mut regions,
                || SharedMMIO::new(spi0.clone()),
                Self::SPI0_BASE,
                S5L8930XSPI::WINDOW_LENGTH,
            );
        }
        regions
    }
}

/// Kept for callers that only need the RAM base from `IOSMemoryLayout`.
pub const RAM_BASE: u32 = RAM_PHYSICAL_BASE;
