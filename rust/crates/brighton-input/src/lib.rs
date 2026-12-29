//! Input events ported from `engine/input/InputEvent.swift`.

/// A touch in the virtual device's own screen coordinates (portrait, origin
/// top-left), never a UI coordinate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchPoint {
    pub x: f64,
    pub y: f64,
    pub touch_id: i64,
}

/// An abstract input event the emulator core can consume, independent of any
/// UI framework.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputEvent {
    TouchBegan(TouchPoint),
    TouchMoved(TouchPoint),
    TouchEnded(TouchPoint),
    HomeButton { pressed: bool },
    PowerButton { pressed: bool },
    VolumeUp { pressed: bool },
    VolumeDown { pressed: bool },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_points_compare_by_value() {
        let point = TouchPoint { x: 10.5, y: 20.25, touch_id: 0 };
        assert_eq!(InputEvent::TouchBegan(point), InputEvent::TouchBegan(point));
        assert_ne!(InputEvent::TouchBegan(point), InputEvent::TouchMoved(point));
        assert_ne!(InputEvent::HomeButton { pressed: true }, InputEvent::HomeButton { pressed: false });
    }
}
