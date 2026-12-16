use anyhow::{anyhow, Context, Result};
use windows::Win32::Graphics::Direct3D11::*;

pub const MAX_PASSES: usize = 24;
const SLOTS: usize = 4;
const MAX_TS: usize = 2 * MAX_PASSES + 4;

#[derive(Clone, Copy, Debug, Default)]
pub struct PassStat {
    pub name: &'static str,
    pub ms: f32,
}

/// GPU timestamp profiler. Every pass is wrapped in a timestamp pair; results for a
/// frame are read 4 frames later (on slot reuse) so nothing ever stalls the GPU pipeline.
pub struct PassTimer {
    disjoint: [ID3D11Query; SLOTS],
    timestamps: [[ID3D11Query; MAX_TS]; SLOTS],
    names: [[&'static str; MAX_PASSES]; SLOTS],
    name_counts: [usize; SLOTS],
    cursor: [usize; SLOTS],
    frame: usize,
    recorded: u64,
    results: Vec<PassStat>,
    total_ms: f32,
    last_valid_frame: u64,
}

impl PassTimer {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let create_query = |kind: D3D11_QUERY| -> Result<ID3D11Query> {
            let desc = D3D11_QUERY_DESC {
                Query: kind,
                MiscFlags: 0,
            };
            let mut q = None;
            unsafe {
                device
                    .CreateQuery(&desc, Some(&mut q))
                    .context("CreateQuery")?;
            }
            q.ok_or_else(|| anyhow!("CreateQuery returned null"))
        };
        let disjoint = [
            create_query(D3D11_QUERY_TIMESTAMP_DISJOINT)?,
            create_query(D3D11_QUERY_TIMESTAMP_DISJOINT)?,
            create_query(D3D11_QUERY_TIMESTAMP_DISJOINT)?,
            create_query(D3D11_QUERY_TIMESTAMP_DISJOINT)?,
        ];
        let mut timestamp_rows: Vec<[ID3D11Query; MAX_TS]> = Vec::with_capacity(SLOTS);
        for _ in 0..SLOTS {
            let mut row: Vec<ID3D11Query> = Vec::with_capacity(MAX_TS);
            for _ in 0..MAX_TS {
                row.push(create_query(D3D11_QUERY_TIMESTAMP)?);
            }
            let arr: [ID3D11Query; MAX_TS] = row
                .try_into()
                .map_err(|_| anyhow!("timestamp query array size mismatch"))?;
            timestamp_rows.push(arr);
        }
        let timestamps: [[ID3D11Query; MAX_TS]; SLOTS] = timestamp_rows
            .try_into()
            .map_err(|_| anyhow!("timestamp slot array size mismatch"))?;

        Ok(Self {
            disjoint,
            timestamps,
            names: [[""; MAX_PASSES]; SLOTS],
            name_counts: [0; SLOTS],
            cursor: [0; SLOTS],
            frame: 0,
            recorded: 0,
            results: Vec::with_capacity(MAX_PASSES),
            total_ms: 0.0,
            last_valid_frame: 0,
        })
    }

    fn record_timestamp(&self, context: &ID3D11DeviceContext, query: &ID3D11Query) {
        unsafe {
            context.End(query);
        }
    }

    /// Call once per output frame before any GPU work.
    pub fn begin_frame(&mut self, context: &ID3D11DeviceContext) {
        // Read the previous results for this ring slot before overwriting its queries.
        if self.recorded >= SLOTS as u64 {
            self.collect(self.frame, context);
        }
        let f = self.frame;
        self.name_counts[f] = 0;
        self.cursor[f] = 1; // slot 0 = frame start timestamp
        unsafe {
            context.Begin(&self.disjoint[f]);
            self.record_timestamp(context, &self.timestamps[f][0]);
        }
    }

    /// Start a named pass. Must be paired with `end_pass`.
    pub fn begin_pass(&mut self, context: &ID3D11DeviceContext, name: &'static str) {
        let f = self.frame;
        let c = self.cursor[f];
        if c + 1 >= MAX_TS || self.name_counts[f] >= MAX_PASSES {
            return;
        }
        self.names[f][self.name_counts[f]] = name;
        self.name_counts[f] += 1;
        self.record_timestamp(context, &self.timestamps[f][c]);
        self.cursor[f] = c + 2;
    }

    /// End the current pass (timestamp is placed right after the start timestamp).
    pub fn end_pass(&mut self, context: &ID3D11DeviceContext) {
        let f = self.frame;
        let c = self.cursor[f];
        if !(1..MAX_TS).contains(&c) {
            return;
        }
        self.record_timestamp(context, &self.timestamps[f][c - 1]);
    }

    pub fn end_frame(&mut self, context: &ID3D11DeviceContext) {
        let f = self.frame;
        let count = self.name_counts[f];
        let total_idx = 1 + 2 * count;
        if total_idx < MAX_TS {
            self.record_timestamp(context, &self.timestamps[f][total_idx]);
        }
        unsafe {
            context.End(&self.disjoint[f]);
        }
        self.recorded += 1;
        self.frame = (self.frame + 1) % SLOTS;
    }

    fn collect(&mut self, slot: usize, context: &ID3D11DeviceContext) {
        let frame_number = self.recorded.saturating_sub(SLOTS as u64) + 1;
        let mut disjoint = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
        let ok = unsafe {
            context
                .GetData(
                    &self.disjoint[slot],
                    Some(&mut disjoint as *mut _ as *mut core::ffi::c_void),
                    std::mem::size_of::<D3D11_QUERY_DATA_TIMESTAMP_DISJOINT>() as u32,
                    D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
                )
                .is_ok()
        };
        if !ok || disjoint.Disjoint.as_bool() || disjoint.Frequency == 0 {
            return;
        }
        let freq = disjoint.Frequency as f64;
        let read_ts = |idx: usize| -> Option<u64> {
            let mut ts: u64 = 0;
            let res = unsafe {
                context.GetData(
                    &self.timestamps[slot][idx],
                    Some(&mut ts as *mut _ as *mut core::ffi::c_void),
                    std::mem::size_of::<u64>() as u32,
                    D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
                )
            };
            res.ok().map(|_| ts)
        };

        let count = self.name_counts[slot];
        self.results.clear();
        let mut total = 0.0f32;
        for i in 0..count {
            let start_idx = 1 + 2 * i;
            let end_idx = start_idx + 1;
            let (Some(t0), Some(t1)) = (read_ts(start_idx), read_ts(end_idx)) else {
                return;
            };
            let ms = ((t1.wrapping_sub(t0)) as f64) * 1000.0 / freq;
            total += ms as f32;
            self.results.push(PassStat {
                name: self.names[slot][i],
                ms: ms as f32,
            });
        }
        if let (Some(t0), Some(t1)) = (read_ts(0), read_ts(1 + 2 * count)) {
            self.total_ms = ((t1.wrapping_sub(t0)) as f64 * 1000.0 / freq) as f32;
        } else {
            self.total_ms = total;
        }
        self.last_valid_frame = frame_number;

        // Update the caller-visible names for the next collection too.
        self.results
            .sort_by(|a, b| b.ms.partial_cmp(&a.ms).unwrap_or(std::cmp::Ordering::Equal));
    }

    /// Per-pass timings from the most recently completed frame.
    pub fn results(&self) -> &[PassStat] {
        &self.results
    }

    /// Total GPU time of the most recently completed frame in milliseconds.
    pub fn total_ms(&self) -> f32 {
        self.total_ms
    }

    pub fn last_valid_frame(&self) -> u64 {
        self.last_valid_frame
    }

    pub fn pass_ms(&self, name: &str) -> f32 {
        self.results
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.ms)
            .unwrap_or(0.0)
    }
}
