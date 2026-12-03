//! GPU time of the path tracer's passes through timestamp queries; absent where the adapter has none.

/// Timestamps around labelled passes of one frame, resolved and read back after the frame is submitted.
#[derive(Debug)]
pub(crate) struct GpuTimer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    period_ns: f32,
    slots: u32,
}

impl GpuTimer {
    /// Passes that can be timed per frame (two timestamps each).
    pub(crate) const PASSES: u32 = 8;

    /// `None` when the device was opened without `TIMESTAMP_QUERY`.
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let slots = Self::PASSES * 2;
        let bytes = u64::from(slots) * 8;
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("gpu timer"),
            ty: wgpu::QueryType::Timestamp,
            count: slots,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu timer resolve"),
            size: bytes,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu timer readback"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Some(Self {
            queries,
            resolve,
            readback,
            period_ns: queue.get_timestamp_period(),
            slots,
        })
    }

    /// Timestamp writes for pass number `pass` (0..PASSES) of a compute pass descriptor.
    pub(crate) fn writes(&self, pass: u32) -> wgpu::ComputePassTimestampWrites<'_> {
        wgpu::ComputePassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(pass * 2),
            end_of_pass_write_index: Some(pass * 2 + 1),
        }
    }

    /// Copies the timestamps into the readback buffer; call after the passes, before `finish`.
    pub(crate) fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.resolve_query_set(&self.queries, 0..self.slots, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.readback, 0, u64::from(self.slots) * 8);
    }

    /// Milliseconds each pass took (0 for passes that did not run). Blocks until the GPU is done.
    pub(crate) fn read_ms(&self, device: &wgpu::Device) -> Vec<f64> {
        let slice = self.readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let ticks: Vec<u64> = match slice.get_mapped_range() {
            Ok(view) => bytemuck::cast_slice(&view).to_vec(),
            Err(_) => vec![0; self.slots as usize],
        };
        self.readback.unmap();
        durations_ms(&ticks, self.period_ns)
    }
}

/// Pairs of (begin, end) ticks to milliseconds; a pair that never ran or went backwards counts as 0.
pub(crate) fn durations_ms(ticks: &[u64], period_ns: f32) -> Vec<f64> {
    ticks
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if pair[0] == 0 || pair[1] <= pair[0] {
                0.0
            } else {
                (pair[1] - pair[0]) as f64 * f64::from(period_ns) / 1.0e6
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::durations_ms;

    #[test]
    fn ticks_become_milliseconds() {
        let ms = durations_ms(&[1_000, 2_001_000, 0, 0, 500, 100], 1.0);
        assert_eq!(ms, vec![2.0, 0.0, 0.0]);
    }
}
