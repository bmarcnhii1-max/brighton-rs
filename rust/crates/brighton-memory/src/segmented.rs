use std::cell::RefCell;
use std::rc::Rc;

use crate::{FastPathRegion, MemoryAccessError, MemoryBus};

/// Routes accesses to the region owning the address. Regions are tried in the
/// order they were added, so an MMIO device added ahead of generic backing wins.
pub struct SegmentedMemoryBus {
    regions: Vec<Box<dyn MemoryBus>>,
    segment_starts: Vec<u64>,
    segment_ends: Vec<u64>,
    segment_regions: Vec<usize>,
    has_undeclared_regions: bool,
}

impl SegmentedMemoryBus {
    pub fn new(regions: Vec<Box<dyn MemoryBus>>) -> Self {
        assert!(
            !regions.is_empty(),
            "SegmentedMemoryBus needs at least one region"
        );
        let mut bus = Self {
            regions,
            segment_starts: Vec::new(),
            segment_ends: Vec::new(),
            segment_regions: Vec::new(),
            has_undeclared_regions: false,
        };
        bus.rebuild_segments();
        bus
    }

    /// Appends a region discovered after construction.
    pub fn add_region(&mut self, region: Box<dyn MemoryBus>) {
        self.regions.push(region);
        self.rebuild_segments();
    }

    fn rebuild_segments(&mut self) {
        self.has_undeclared_regions = self.regions.iter().any(|region| region.window().is_none());
        let mut boundaries: Vec<u64> = Vec::new();
        for region in &self.regions {
            if let Some((first, count)) = region.window() {
                boundaries.push(u64::from(first));
                boundaries.push(u64::from(first) + count);
            }
        }
        boundaries.sort_unstable();
        boundaries.dedup();

        let mut starts = Vec::new();
        let mut ends = Vec::new();
        let mut owners: Vec<usize> = Vec::new();
        for pair in boundaries.windows(2) {
            let (low, high) = (pair[0], pair[1]);
            let Some(owner) = self.regions.iter().position(|region| {
                region
                    .window()
                    .is_some_and(|(first, count)| u64::from(first) <= low && high <= u64::from(first) + count)
            }) else {
                continue;
            };
            if owners.last() == Some(&owner) && ends.last() == Some(&low) {
                *ends.last_mut().expect("ends has the same length as owners") = high;
            } else {
                starts.push(low);
                ends.push(high);
                owners.push(owner);
            }
        }
        self.segment_starts = starts;
        self.segment_ends = ends;
        self.segment_regions = owners;
    }

    fn region_index(&self, address: u32) -> Option<usize> {
        let a = u64::from(address);
        let mut low: isize = 0;
        let mut high: isize = self.segment_starts.len() as isize - 1;
        while low <= high {
            let mid = ((low + high) / 2) as usize;
            if a < self.segment_starts[mid] {
                high = mid as isize - 1;
            } else if a >= self.segment_ends[mid] {
                low = mid as isize + 1;
            } else {
                return Some(self.segment_regions[mid]);
            }
        }
        None
    }

    fn dispatch<R>(
        &mut self,
        address: u32,
        mut operation: impl FnMut(&mut dyn MemoryBus) -> Result<R, MemoryAccessError>,
    ) -> Result<R, MemoryAccessError> {
        if let Some(index) = self.region_index(address) {
            return operation(&mut *self.regions[index]);
        }
        if !self.has_undeclared_regions {
            return Err(MemoryAccessError::UnmappedAddress(address));
        }
        for region in self.regions.iter_mut() {
            if region.window().is_none() {
                match operation(&mut **region) {
                    Ok(value) => return Ok(value),
                    Err(MemoryAccessError::UnmappedAddress(_)) => continue,
                    Err(error) => return Err(error),
                }
            }
        }
        Err(MemoryAccessError::UnmappedAddress(address))
    }
}

impl MemoryBus for SegmentedMemoryBus {
    fn length(&self) -> usize {
        self.regions.iter().map(|region| region.length()).sum()
    }

    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        self.dispatch(address, |region| region.read_byte(address))
    }

    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        self.dispatch(address, |region| region.read_word16(address))
    }

    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        self.dispatch(address, |region| region.read_word32(address))
    }

    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        self.dispatch(address, |region| region.write_byte(value, address))
    }

    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        self.dispatch(address, |region| region.write_word16(value, address))
    }

    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        self.dispatch(address, |region| region.write_word32(value, address))
    }

    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        self.dispatch(address, |region| region.write_bytes(bytes, address))
    }

    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        self.dispatch(address, |region| region.read_bytes(count, address))
    }

    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        for region in self.regions.iter_mut() {
            if let Some(found) = region.fast_path_region(address) {
                return Some(found);
            }
        }
        None
    }
}

struct SharedTable {
    regions: Vec<Rc<RefCell<Box<dyn MemoryBus>>>>,
    segment_starts: Vec<u64>,
    segment_ends: Vec<u64>,
    segment_regions: Vec<usize>,
    has_undeclared_regions: bool,
}

impl SharedTable {
    fn rebuild_segments(&mut self) {
        self.has_undeclared_regions = self
            .regions
            .iter()
            .any(|region| region.borrow().window().is_none());
        let mut boundaries: Vec<u64> = Vec::new();
        for region in &self.regions {
            if let Some((first, count)) = region.borrow().window() {
                boundaries.push(u64::from(first));
                boundaries.push(u64::from(first) + count);
            }
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        let mut owners: Vec<usize> = Vec::new();
        for pair in boundaries.windows(2) {
            let (low, high) = (pair[0], pair[1]);
            let Some(owner) = self.regions.iter().position(|region| {
                region.borrow().window().is_some_and(|(first, count)| {
                    u64::from(first) <= low && high <= u64::from(first) + count
                })
            }) else {
                continue;
            };
            if owners.last() == Some(&owner) && ends.last() == Some(&low) {
                *ends.last_mut().expect("ends has the same length as owners") = high;
            } else {
                starts.push(low);
                ends.push(high);
                owners.push(owner);
            }
        }
        self.segment_starts = starts;
        self.segment_ends = ends;
        self.segment_regions = owners;
    }

    fn region_index(&self, address: u32) -> Option<usize> {
        let a = u64::from(address);
        let mut low: isize = 0;
        let mut high: isize = self.segment_starts.len() as isize - 1;
        while low <= high {
            let mid = ((low + high) / 2) as usize;
            if a < self.segment_starts[mid] {
                high = mid as isize - 1;
            } else if a >= self.segment_ends[mid] {
                low = mid as isize + 1;
            } else {
                return Some(self.segment_regions[mid]);
            }
        }
        None
    }
}

/// A segmented physical bus whose regions are individually shared, so device
/// callbacks can access guest memory re-entrantly while the CPU is inside an
/// MMIO region (for example CDMA walking a descriptor chain from a register
/// write). Clones share the same regions.
#[derive(Clone)]
pub struct SharedSegmentedMemoryBus {
    inner: Rc<RefCell<SharedTable>>,
}

impl SharedSegmentedMemoryBus {
    pub fn new(regions: Vec<Box<dyn MemoryBus>>) -> Self {
        assert!(!regions.is_empty(), "SharedSegmentedMemoryBus needs at least one region");
        let regions = regions
            .into_iter()
            .map(|region| Rc::new(RefCell::new(region)))
            .collect();
        let mut table = SharedTable {
            regions,
            segment_starts: Vec::new(),
            segment_ends: Vec::new(),
            segment_regions: Vec::new(),
            has_undeclared_regions: false,
        };
        table.rebuild_segments();
        Self {
            inner: Rc::new(RefCell::new(table)),
        }
    }

    pub fn add_region(&mut self, region: Box<dyn MemoryBus>) {
        let mut table = self.inner.borrow_mut();
        table.regions.push(Rc::new(RefCell::new(region)));
        table.rebuild_segments();
    }

    pub fn length_shared(&self) -> usize {
        let regions: Vec<Rc<RefCell<Box<dyn MemoryBus>>>> = {
            let table = self.inner.borrow();
            table.regions.clone()
        };
        regions.iter().map(|region| region.borrow().length()).sum()
    }

    fn dispatch<R>(
        &self,
        address: u32,
        mut operation: impl FnMut(&mut dyn MemoryBus) -> Result<R, MemoryAccessError>,
    ) -> Result<R, MemoryAccessError> {
        let (target, has_undeclared, count) = {
            let table = self.inner.borrow();
            (
                table.region_index(address),
                table.has_undeclared_regions,
                table.regions.len(),
            )
        };
        if let Some(index) = target {
            let region = {
                let table = self.inner.borrow();
                table.regions[index].clone()
            };
            let mut guard = region.borrow_mut();
            return operation(&mut **guard);
        }
        if !has_undeclared {
            return Err(MemoryAccessError::UnmappedAddress(address));
        }
        for index in 0..count {
            let region = {
                let table = self.inner.borrow();
                table.regions[index].clone()
            };
            let mut guard = region.borrow_mut();
            if guard.window().is_some() {
                continue;
            }
            match operation(&mut **guard) {
                Ok(value) => return Ok(value),
                Err(MemoryAccessError::UnmappedAddress(_)) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(MemoryAccessError::UnmappedAddress(address))
    }

    pub fn read_byte_shared(&self, address: u32) -> Result<u8, MemoryAccessError> {
        self.dispatch(address, |region| region.read_byte(address))
    }
    pub fn read_word16_shared(&self, address: u32) -> Result<u16, MemoryAccessError> {
        self.dispatch(address, |region| region.read_word16(address))
    }
    pub fn read_word32_shared(&self, address: u32) -> Result<u32, MemoryAccessError> {
        self.dispatch(address, |region| region.read_word32(address))
    }
    pub fn write_byte_shared(
        &self,
        value: u8,
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        self.dispatch(address, |region| region.write_byte(value, address))
    }
    pub fn write_word16_shared(
        &self,
        value: u16,
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        self.dispatch(address, |region| region.write_word16(value, address))
    }
    pub fn write_word32_shared(
        &self,
        value: u32,
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        self.dispatch(address, |region| region.write_word32(value, address))
    }
    pub fn write_bytes_shared(
        &self,
        bytes: &[u8],
        address: u32,
    ) -> Result<(), MemoryAccessError> {
        self.dispatch(address, |region| region.write_bytes(bytes, address))
    }
    pub fn read_bytes_shared(
        &self,
        count: usize,
        address: u32,
    ) -> Result<Vec<u8>, MemoryAccessError> {
        self.dispatch(address, |region| region.read_bytes(count, address))
    }
    pub fn fast_path_region_shared(&self, address: u32) -> Option<FastPathRegion> {
        let count = self.inner.borrow().regions.len();
        for index in 0..count {
            let region = {
                let table = self.inner.borrow();
                table.regions[index].clone()
            };
            let mut guard = region.borrow_mut();
            if let Some(found) = guard.fast_path_region(address) {
                return Some(found);
            }
        }
        None
    }
}

impl MemoryBus for SharedSegmentedMemoryBus {
    fn length(&self) -> usize {
        self.length_shared()
    }

    fn read_byte(&mut self, address: u32) -> Result<u8, MemoryAccessError> {
        self.read_byte_shared(address)
    }
    fn read_word16(&mut self, address: u32) -> Result<u16, MemoryAccessError> {
        self.read_word16_shared(address)
    }
    fn read_word32(&mut self, address: u32) -> Result<u32, MemoryAccessError> {
        self.read_word32_shared(address)
    }
    fn write_byte(&mut self, value: u8, address: u32) -> Result<(), MemoryAccessError> {
        self.write_byte_shared(value, address)
    }
    fn write_word16(&mut self, value: u16, address: u32) -> Result<(), MemoryAccessError> {
        self.write_word16_shared(value, address)
    }
    fn write_word32(&mut self, value: u32, address: u32) -> Result<(), MemoryAccessError> {
        self.write_word32_shared(value, address)
    }
    fn write_bytes(&mut self, bytes: &[u8], address: u32) -> Result<(), MemoryAccessError> {
        self.write_bytes_shared(bytes, address)
    }
    fn read_bytes(&mut self, count: usize, address: u32) -> Result<Vec<u8>, MemoryAccessError> {
        self.read_bytes_shared(count, address)
    }
    fn fast_path_region(&mut self, address: u32) -> Option<FastPathRegion> {
        self.fast_path_region_shared(address)
    }
}
