//! The DMA endpoint protocol ported from `S5L8930XCDMA.swift`'s `DMAEndpoint`.
//!
//! Methods take `&self` because endpoints can be re-entered while a
//! peripheral is in the middle of an operation (the real hardware clocks a
//! byte and immediately asks the controller for another).

pub trait DMAEndpoint {
    /// Bytes the endpoint can take now (for memory-to-peripheral).
    fn dma_space(&self) -> usize;
    fn dma_push(&self, byte: u8);
    /// Bytes waiting (for peripheral-to-memory).
    fn dma_available(&self) -> usize;
    fn dma_pop(&self) -> u8;
}
