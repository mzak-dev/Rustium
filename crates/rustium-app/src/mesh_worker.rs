//! Meshes chunks on a worker thread so a large edit or an import does not stall the frame.
//!
//! The frame sends `(shape, chunk)` jobs with a copy of the Shape (cheap: chunks are shared copy-on-write) and takes
//! finished meshes back. Every job carries a generation; a result is only taken when no newer job or reset has been
//! issued for its chunk since, so an old mesh never overwrites a newer edit.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};

use rustium_core::{ChunkCoord, ChunkMesh, Shape, ShapeId, Transparency, mesh_chunk};

struct Job {
    shape_id: ShapeId,
    coord: ChunkCoord,
    shape: Shape,
    transparency: Transparency,
    epoch: u64,
    generation: u64,
}

/// A finished mesh.
pub(crate) struct Meshed {
    pub(crate) shape_id: ShapeId,
    pub(crate) coord: ChunkCoord,
    pub(crate) mesh: ChunkMesh,
    epoch: u64,
    generation: u64,
}

pub(crate) struct MeshWorker {
    jobs: Sender<Job>,
    results: Receiver<Meshed>,
    epoch: u64,
    latest: HashMap<(ShapeId, ChunkCoord), u64>,
    next_generation: u64,
    in_flight: usize,
}

impl MeshWorker {
    /// Starts the worker thread; `None` when the platform cannot (the caller then meshes on the frame).
    pub(crate) fn start() -> Option<Self> {
        let (jobs, job_receiver) = mpsc::channel::<Job>();
        let (result_sender, results) = mpsc::channel();
        std::thread::Builder::new()
            .name("mesher".to_owned())
            .spawn(move || {
                for job in job_receiver {
                    let mut mesh = ChunkMesh::default();
                    mesh_chunk(&job.shape, job.coord, &job.transparency, &mut mesh);
                    let done = Meshed {
                        shape_id: job.shape_id,
                        coord: job.coord,
                        mesh,
                        epoch: job.epoch,
                        generation: job.generation,
                    };
                    if result_sender.send(done).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            jobs,
            results,
            epoch: 0,
            latest: HashMap::new(),
            next_generation: 0,
            in_flight: 0,
        })
    }

    /// Queues `coord` of `shape`; any earlier job for it becomes stale.
    pub(crate) fn submit(&mut self, shape_id: ShapeId, coord: ChunkCoord, shape: Shape, transparency: &Transparency) {
        self.next_generation += 1;
        self.latest.insert((shape_id, coord), self.next_generation);
        let job = Job {
            shape_id,
            coord,
            shape,
            transparency: transparency.clone(),
            epoch: self.epoch,
            generation: self.next_generation,
        };
        if self.jobs.send(job).is_ok() {
            self.in_flight += 1;
        }
    }

    /// The chunk was meshed on the frame instead: whatever is still in flight for it is stale.
    pub(crate) fn supersede(&mut self, shape_id: ShapeId, coord: ChunkCoord) {
        self.next_generation += 1;
        self.latest.insert((shape_id, coord), self.next_generation);
    }

    /// Every GPU chunk was dropped: all results in flight are stale.
    pub(crate) fn reset(&mut self) {
        self.epoch += 1;
        self.latest.clear();
    }

    /// Jobs sent whose result has not been taken yet.
    pub(crate) fn pending(&self) -> usize {
        self.in_flight
    }

    /// Finished meshes that are still current.
    pub(crate) fn take(&mut self) -> Vec<Meshed> {
        let mut fresh = Vec::new();
        while let Ok(done) = self.results.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            let key = (done.shape_id, done.coord);
            if done.epoch == self.epoch && self.latest.get(&key) == Some(&done.generation) {
                self.latest.remove(&key);
                fresh.push(done);
            }
        }
        fresh
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use glam::IVec3;
    use rustium_core::{Brush, ColorId, Command, Face, HitTarget, Mirror, NodeId, RayHit, Scene, VoxelTool, apply};

    use super::*;

    fn painted_scene() -> (Scene, ShapeId) {
        let mut scene = Scene::new();
        let model = scene.node(NodeId::ROOT).unwrap().children()[0];
        for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let command = Command::ApplyBrush {
                model,
                tool: VoxelTool::Attach,
                brush: Brush::default(),
                hit: RayHit {
                    voxel: IVec3::new(x, -1, z),
                    face: Face::PosY,
                    target: HitTarget::Ground,
                },
                end: None,
                color: ColorId::new(5).unwrap(),
                mirror: Mirror::default(),
            };
            apply(&mut scene, &command).unwrap();
        }
        let shape_id = scene.model_shape(model).unwrap().0;
        (scene, shape_id)
    }

    fn wait_for(worker: &mut MeshWorker, count: usize) -> Vec<Meshed> {
        let started = Instant::now();
        let mut got = Vec::new();
        while got.len() < count && started.elapsed() < Duration::from_secs(5) {
            got.extend(worker.take());
            std::thread::sleep(Duration::from_millis(2));
        }
        got
    }

    #[test]
    fn a_worker_mesh_equals_the_one_made_on_the_frame() {
        let (scene, shape_id) = painted_scene();
        let shape = scene.shape(shape_id).unwrap();
        let coord = ChunkCoord::of(IVec3::ZERO);
        let mut worker = MeshWorker::start().unwrap();
        worker.submit(shape_id, coord, shape.clone(), &Transparency::OPAQUE);
        let got = wait_for(&mut worker, 1);
        assert_eq!(got.len(), 1);
        let mut direct = ChunkMesh::default();
        mesh_chunk(shape, coord, &Transparency::OPAQUE, &mut direct);
        assert_eq!(got[0].mesh.indices, direct.indices);
        assert_eq!(got[0].mesh.vertices.len(), direct.vertices.len());
        assert_eq!(worker.pending(), 0);
    }

    #[test]
    fn superseded_and_reset_results_are_dropped() {
        let (scene, shape_id) = painted_scene();
        let shape = scene.shape(shape_id).unwrap();
        let coord = ChunkCoord::of(IVec3::ZERO);
        let mut worker = MeshWorker::start().unwrap();
        worker.submit(shape_id, coord, shape.clone(), &Transparency::OPAQUE);
        worker.supersede(shape_id, coord);
        worker.submit(shape_id, coord, shape.clone(), &Transparency::OPAQUE);
        worker.reset();
        worker.submit(shape_id, coord, shape.clone(), &Transparency::OPAQUE);
        let started = Instant::now();
        let mut fresh = Vec::new();
        while worker.pending() > 0 && started.elapsed() < Duration::from_secs(5) {
            fresh.extend(worker.take());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(fresh.len(), 1, "only the job after the reset is current");
    }
}
