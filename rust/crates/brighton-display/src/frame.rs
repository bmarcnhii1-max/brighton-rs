//! Frame presentation helpers ported from `core/display/brighton_frame.c`:
//! a presented-frame cache, the display deadline scheduler, and BGRA-to-RGBA
//! conversion for Android native windows.

use std::fmt;

/// Error returned by frame helpers, corresponding to the C `-1` failure code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameError {
    /// Null/empty buffer, capacity mismatch, zero dimension, or arithmetic
    /// overflow in the RGBA conversion arguments.
    Invalid,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => f.write_str("invalid frame argument"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Result type for frame helpers.
pub type FrameResult<T> = Result<T, FrameError>;

/// Cached copy of the last successfully presented frame.
///
/// Mirrors `struct brighton_frame_cache`: `pixels` is the previous frame
/// storage (its length is the C `capacity`) and `valid` is cleared when the
/// surface changes or before the first successful presentation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameCache {
    /// Cached frame bytes; its length is the cache capacity.
    pub pixels: Vec<u8>,
    /// Whether `pixels` contains a presented frame.
    pub valid: bool,
}

impl FrameCache {
    /// Creates an empty, invalid cache with storage for `capacity` bytes.
    pub fn new(capacity: usize) -> Self {
        Self {
            pixels: vec![0u8; capacity],
            valid: false,
        }
    }

    /// Builds a cache over existing storage, marking it valid when requested.
    pub fn from_pixels(pixels: Vec<u8>, valid: bool) -> Self {
        Self { pixels, valid }
    }

    /// Cache storage capacity in bytes.
    pub fn capacity(&self) -> usize {
        self.pixels.len()
    }

    /// Cached frame bytes.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Whether the cache currently holds a valid presented frame.
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    /// Marks the cache invalid (call when the surface changes).
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    /// Reports whether `pixels` differs from the cached frame.
    ///
    /// Returns `Err` when the cache has no storage, `pixels` is empty, or
    /// `pixels.len()` differs from the cache capacity.
    pub fn changed(&self, pixels: &[u8]) -> FrameResult<bool> {
        if self.pixels.is_empty() || pixels.is_empty() || pixels.len() != self.pixels.len() {
            return Err(FrameError::Invalid);
        }
        Ok(!self.valid || self.pixels != pixels)
    }

    /// Copies `pixels` into the cache and marks it valid.
    ///
    /// Commit only after successful presentation; returns `Err` and leaves
    /// the cache untouched on an invalid length/empty input.
    pub fn commit(&mut self, pixels: &[u8]) -> FrameResult<()> {
        if self.pixels.is_empty() || pixels.is_empty() || pixels.len() != self.pixels.len() {
            return Err(FrameError::Invalid);
        }
        self.pixels.copy_from_slice(pixels);
        self.valid = true;
        Ok(())
    }
}

/// Computes the next display deadline from an existing `deadline`, `now` and
/// frame `period`.
///
/// If `period` is zero or `now` has not reached `deadline`, returns `deadline`
/// unchanged. Otherwise advances to the first deadline strictly after `now`,
/// saturating at `u64::MAX` on overflow.
pub fn next_deadline(deadline: u64, now: u64, period: u64) -> u64 {
    if period == 0 || now < deadline {
        return deadline;
    }
    let remaining = period - (now - deadline) % period;
    if remaining > u64::MAX - now {
        u64::MAX
    } else {
        now + remaining
    }
}

/// Converts tightly packed BGRA source pixels into RGBA destination pixels
/// with an opaque alpha byte, honoring a destination stride in pixels.
///
/// Matches `brighton_frame_rgba`: Android native windows consume RGBA while
/// iOS scanout supplies BGRA. Destination padding bytes beyond each row are
/// left untouched. Empty buffers/dimensions, `stride_pixels < width`, or any
/// size overflow returns [`FrameError::Invalid`] without modifying output.
pub fn rgba(
    source: &[u8],
    destination: &mut [u8],
    width: usize,
    height: usize,
    stride_pixels: usize,
) -> FrameResult<()> {
    if width == 0
        || height == 0
        || stride_pixels < width
        || stride_pixels > usize::MAX / 4
        || height > usize::MAX / (stride_pixels * 4)
        || width > usize::MAX / 4
        || height > usize::MAX / (width * 4)
    {
        return Err(FrameError::Invalid);
    }
    let source_needed = width
        .checked_mul(height)
        .and_then(|value| value.checked_mul(4))
        .ok_or(FrameError::Invalid)?;
    let destination_needed = stride_pixels
        .checked_mul(height)
        .and_then(|value| value.checked_mul(4))
        .ok_or(FrameError::Invalid)?;
    if source.len() < source_needed || destination.len() < destination_needed {
        return Err(FrameError::Invalid);
    }

    for y in 0..height {
        for x in 0..width {
            let pixel = (y * width + x) * 4;
            let target = (y * stride_pixels + x) * 4;
            destination[target] = source[pixel + 2];
            destination[target + 1] = source[pixel + 1];
            destination[target + 2] = source[pixel];
            destination[target + 3] = 255;
        }
    }
    Ok(())
}
