//! The game's D3D11 time per frame from gi-dlss's own timestamp queries on its immediate context.

use windows::Win32::Graphics::Direct3D11::{
    D3D11_ASYNC_GETDATA_DONOTFLUSH, D3D11_QUERY, D3D11_QUERY_DATA_TIMESTAMP_DISJOINT, D3D11_QUERY_DESC, D3D11_QUERY_TIMESTAMP,
    D3D11_QUERY_TIMESTAMP_DISJOINT, ID3D11Device, ID3D11DeviceContext, ID3D11Query,
};

/// Results are read three frames late, so four slots never wait on the GPU.
const SLOTS: usize = 4;

struct Slot {
    disjoint: ID3D11Query,
    start: ID3D11Query,
    end: ID3D11Query,
    pending: bool,
}

pub struct GpuTimer {
    slots: Vec<Slot>,
    next: usize,
    open: Option<usize>,
}

fn query(device: &ID3D11Device, kind: D3D11_QUERY) -> Result<ID3D11Query, String> {
    let desc = D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 };
    let mut query = None;
    unsafe { device.CreateQuery(&desc, Some(&mut query)) }.map_err(|e| format!("CreateQuery: {e}"))?;
    query.ok_or_else(|| "CreateQuery returned null".into())
}

/// windows-rs folds S_FALSE (not ready) into Ok, so an unready query reads as zeroes.
unsafe fn read<T: Default>(context: &ID3D11DeviceContext, query: &ID3D11Query) -> Option<T> {
    let mut value = T::default();
    let flags = D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32;
    let result = unsafe { context.GetData(query, Some((&mut value as *mut T).cast()), size_of::<T>() as u32, flags) };
    result.is_ok().then_some(value)
}

impl GpuTimer {
    pub fn create(device: &ID3D11Device) -> Result<GpuTimer, String> {
        let mut slots = Vec::with_capacity(SLOTS);
        for _ in 0..SLOTS {
            slots.push(Slot {
                disjoint: query(device, D3D11_QUERY_TIMESTAMP_DISJOINT)?,
                start: query(device, D3D11_QUERY_TIMESTAMP)?,
                end: query(device, D3D11_QUERY_TIMESTAMP)?,
                pending: false,
            });
        }
        Ok(GpuTimer { slots, next: 0, open: None })
    }

    /// Right after the Reflex sleep, where the game's next frame starts.
    pub fn begin(&mut self, context: &ID3D11DeviceContext) {
        if self.open.is_some() {
            return;
        }
        let slot = &mut self.slots[self.next];
        // A slot the GPU never finished is simply reused.
        slot.pending = false;
        unsafe {
            context.Begin(&slot.disjoint);
            context.End(&slot.start);
        }
        self.open = Some(self.next);
    }

    /// At the game's Present, before gi-dlss copies the frame.
    pub fn end(&mut self, context: &ID3D11DeviceContext) {
        let Some(index) = self.open.take() else { return };
        let slot = &mut self.slots[index];
        unsafe {
            context.End(&slot.end);
            context.End(&slot.disjoint);
        }
        slot.pending = true;
        self.next = (index + 1) % SLOTS;
    }

    /// Hands every finished frame's span in microseconds to `sink`; never flushes or waits.
    pub fn collect(&mut self, context: &ID3D11DeviceContext, mut sink: impl FnMut(u32)) {
        for offset in 0..SLOTS {
            let slot = &mut self.slots[(self.next + offset) % SLOTS];
            if !slot.pending {
                continue;
            }
            let disjoint = unsafe { read::<D3D11_QUERY_DATA_TIMESTAMP_DISJOINT>(context, &slot.disjoint) };
            let Some(disjoint) = disjoint.filter(|d| d.Frequency != 0) else { continue };
            slot.pending = false;
            if disjoint.Disjoint.as_bool() {
                continue;
            }
            let start = unsafe { read::<u64>(context, &slot.start) }.unwrap_or(0);
            let end = unsafe { read::<u64>(context, &slot.end) }.unwrap_or(0);
            if start != 0 && end > start {
                sink(((end - start) as f64 * 1e6 / disjoint.Frequency as f64).min(u32::MAX as f64) as u32);
            }
        }
    }
}
