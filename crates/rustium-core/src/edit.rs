use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use glam::IVec3;

use crate::chunk::{Chunk, ChunkCoord};
use crate::ids::{NodeId, ShapeId};
use crate::material_graph::MaterialGraph;
use crate::node::Graph;
use crate::palette::Palette;
use crate::scene::Scene;
use crate::selection::Selection;
use crate::shape::{Shape, Volume, Voxel};

/// What kind of change an [`Edit`] made; the interface turns it into a History label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    /// Voxels were added.
    Attach,
    /// Voxels were removed.
    Erase,
    /// Voxels changed Color.
    Paint,
    /// A Fill changed voxels.
    Fill,
    /// Selected voxels moved inside their Model.
    MoveVoxels,
    /// A Model was created.
    NewModel,
    /// A Group was created.
    NewGroup,
    /// A Node was copied with its own Shapes.
    Duplicate,
    /// A Node was copied sharing its Shapes.
    DuplicateAsInstance,
    /// A Model got a Shape of its own.
    MakeUnique,
    /// A Node was deleted.
    Delete,
    /// A Node was renamed.
    Rename,
    /// A Node was hidden or shown.
    Hide,
    /// A Node was locked or unlocked.
    Lock,
    /// Models were merged into one.
    Merge,
    /// A Selection became a new Model.
    Split,
    /// A Node moved to another place in the tree.
    MoveNode,
    /// A Node's Transform changed.
    Transform,
    /// The constants of a material graph were edited.
    EditGraph,
    /// A material graph was created.
    CreateGraph,
    /// A Color was assigned to a material graph.
    AssignGraph,
    /// A Material was copied.
    DuplicateGraph,
    /// A Material was deleted.
    DeleteGraph,
    /// A Material was renamed.
    RenameGraph,
    /// "Casts shadow" of a Material was switched.
    CastsShadow,
    /// A node was added to a Material graph.
    AddGraphNode,
    /// Nodes were removed from a Material graph.
    RemoveGraphNodes,
    /// Nodes or frames of a Material graph moved.
    MoveGraphNodes,
    /// Two sockets of a Material graph were linked.
    ConnectGraph,
    /// A link of a Material graph was removed.
    DisconnectGraph,
    /// A node's parameter or input constant changed.
    SetGraphParam,
    /// A node of a Material graph was renamed.
    RenameGraphNode,
    /// A node's Bypass was switched.
    BypassGraphNode,
    /// A frame of a Material graph was moved or removed.
    GraphFrame,
    /// A frame of a Material graph was renamed.
    RenameGraphFrame,
    /// A frame of a Material graph was resized.
    ResizeGraphFrame,
    /// A frame was added to a Material graph.
    AddGraphFrame,
    /// Nodes of a Material graph were copied.
    DuplicateGraphNodes,
    /// A batch of voxels was set or erased at explicit positions.
    SetVoxels,
    /// The base color of a Palette entry changed.
    SetColor,
    /// A script ran.
    Script,
}

/// One named, undoable change: the chunks it touched before and after, the Volumes, and a snapshot of the node
/// graph when the graph changed.
#[derive(Debug, Clone)]
pub struct Edit {
    kind: EditKind,
    graph: Option<GraphChange>,
    chunks: Vec<ChunkChange>,
    volumes: Vec<VolumeChange>,
    created: Vec<NodeId>,
    materials: Option<MaterialsChange>,
    /// The voxel Selection before and after, so undo and redo can put it back.
    selection: Option<(Selection, Selection)>,
}

/// The Palette and material graphs before and after an Edit; both are small, so a snapshot is cheap.
#[derive(Debug, Clone, PartialEq)]
struct MaterialsChange {
    before: (Palette, Vec<MaterialGraph>),
    after: (Palette, Vec<MaterialGraph>),
}

#[derive(Debug, Clone)]
struct GraphChange {
    before: Arc<Graph>,
    after: Arc<Graph>,
}

/// Which of a chunk's six faces have a changed voxel on their outermost layer: bit `2 * axis` for the low face of an
/// axis, `2 * axis + 1` for the high one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Borders(u8);

impl Borders {
    /// No border changed: only the chunk itself needs meshing again.
    pub const NONE: Self = Self(0);
    /// Every border changed.
    pub const ALL: Self = Self(0b11_1111);

    /// The borders where `before` and `after` differ; a missing chunk reads as empty.
    pub fn changed(before: Option<&Chunk>, after: Option<&Chunk>) -> Self {
        let last = crate::CHUNK_SIZE - 1;
        let differs = |local| before.and_then(|chunk| chunk.get(local)) != after.and_then(|chunk| chunk.get(local));
        let mut bits = 0u8;
        for axis in 0..3usize {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for (side, layer) in [(0u8, 0), (1, last)] {
                let bit = 1 << (2 * axis + usize::from(side));
                if bits & bit != 0 {
                    continue;
                }
                'layer: for a in 0..=last {
                    for b in 0..=last {
                        let mut local = IVec3::ZERO;
                        local[axis] = layer;
                        local[u] = a;
                        local[v] = b;
                        if differs(local) {
                            bits |= bit;
                            break 'layer;
                        }
                    }
                }
            }
        }
        Self(bits)
    }

    /// Chunk offsets whose meshes read a changed border voxel, not counting the chunk itself.
    ///
    /// Every offset is made of the touched directions, at most one per axis, so a change on two borders also reaches
    /// the edge neighbour between them (ambient occlusion samples diagonally).
    pub fn neighbour_offsets(self) -> Vec<IVec3> {
        let options = |axis: usize| -> [i32; 3] {
            let low = self.0 & (1 << (2 * axis)) != 0;
            let high = self.0 & (1 << (2 * axis + 1)) != 0;
            [0, -i32::from(low), i32::from(high)]
        };
        let mut offsets = Vec::new();
        for x in options(0) {
            for y in options(1) {
                for z in options(2) {
                    let offset = IVec3::new(x, y, z);
                    if offset != IVec3::ZERO && !offsets.contains(&offset) {
                        offsets.push(offset);
                    }
                }
            }
        }
        offsets
    }
}

#[derive(Debug, Clone)]
struct ChunkChange {
    shape: ShapeId,
    coord: ChunkCoord,
    before: Option<Arc<Chunk>>,
    after: Option<Arc<Chunk>>,
}

#[derive(Debug, Clone)]
struct VolumeChange {
    shape: ShapeId,
    before: Option<Volume>,
    after: Option<Volume>,
}

impl Edit {
    /// An Edit that only changed Palette entries or material graphs.
    pub(crate) fn materials_change(kind: EditKind, scene: &Scene, before: (Palette, Vec<MaterialGraph>)) -> Self {
        Self {
            kind,
            graph: None,
            chunks: Vec::new(),
            volumes: Vec::new(),
            created: Vec::new(),
            materials: Some(MaterialsChange {
                before,
                after: (scene.palette.clone(), scene.material_graphs.clone()),
            }),
            selection: None,
        }
    }

    /// Whether the Edit changed Colors or material graphs, so the GPU copy must be uploaded again.
    pub fn touches_materials(&self) -> bool {
        self.materials.is_some()
    }

    /// Replaces the kind, e.g. to label the Edits of a whole script run.
    #[must_use]
    pub fn with_kind(mut self, kind: EditKind) -> Self {
        self.kind = kind;
        self
    }

    /// What the Edit did.
    pub fn kind(&self) -> EditKind {
        self.kind
    }

    /// Records the voxel Selection before and after the Edit; undo and redo hand it back.
    #[must_use]
    pub fn with_selection(mut self, before: Selection, after: Selection) -> Self {
        self.selection = Some((before, after));
        self
    }

    /// The Selection before the Edit, if it was recorded.
    pub fn selection_before(&self) -> Option<&Selection> {
        self.selection.as_ref().map(|(before, _)| before)
    }

    /// The Selection after the Edit, if it was recorded.
    pub fn selection_after(&self) -> Option<&Selection> {
        self.selection.as_ref().map(|(_, after)| after)
    }

    /// Whether the Edit ends where it started (a Move dragged out and back), so it is not worth a History step.
    pub fn is_noop(&self) -> bool {
        self.created.is_empty()
            && self.chunks.iter().all(|change| change.before == change.after)
            && self.volumes.iter().all(|change| change.before == change.after)
            && self
                .graph
                .as_ref()
                .is_none_or(|change| Arc::ptr_eq(&change.before, &change.after) || change.before == change.after)
            && self
                .materials
                .as_ref()
                .is_none_or(|change| change.before == change.after)
    }

    /// Every voxel the Edit changed: its Shape, position, and the voxel before and after.
    // ponytail: scans each touched chunk whole (32³); fine for strokes, track changed cells if huge Edits lag.
    pub fn voxel_changes(&self) -> Vec<(ShapeId, IVec3, Voxel, Voxel)> {
        let read = |chunk: &Option<Arc<Chunk>>, local| chunk.as_ref().and_then(|chunk| chunk.get(local));
        let size = crate::CHUNK_SIZE;
        let mut changes = Vec::new();
        for change in self.chunks.iter().filter(|change| change.before != change.after) {
            for y in 0..size {
                for z in 0..size {
                    for x in 0..size {
                        let local = IVec3::new(x, y, z);
                        let (before, after) = (read(&change.before, local), read(&change.after, local));
                        if before != after {
                            changes.push((change.shape, change.coord.origin() + local, before, after));
                        }
                    }
                }
            }
        }
        changes
    }

    /// Chunks whose voxels the Edit changed, with the Shape they belong to.
    pub fn changed_chunks(&self) -> impl Iterator<Item = (ShapeId, ChunkCoord)> + '_ {
        self.chunks.iter().map(|change| (change.shape, change.coord))
    }

    /// Like [`Self::changed_chunks`], with the borders of each chunk where a voxel changed.
    ///
    /// The mesh of a chunk reads a one-voxel border from its neighbours (hidden faces, ambient occlusion), so only the
    /// neighbours next to a changed border voxel need meshing again.
    pub fn changed_chunk_borders(&self) -> impl Iterator<Item = (ShapeId, ChunkCoord, Borders)> + '_ {
        self.chunks.iter().map(|change| {
            let borders = if change.before == change.after {
                Borders::NONE
            } else {
                Borders::changed(change.before.as_deref(), change.after.as_deref())
            };
            (change.shape, change.coord, borders)
        })
    }

    /// Whether the Edit changed the node graph (the tree, names, Transforms, flags).
    pub fn graph_changed(&self) -> bool {
        self.graph.is_some()
    }

    /// Nodes the Edit created.
    pub fn created_nodes(&self) -> &[NodeId] {
        &self.created
    }

    /// Folds a later Edit into this one so a whole gesture undoes as a single step.
    #[must_use]
    pub fn merge(mut self, later: Self) -> Self {
        for change in later.chunks {
            match self
                .chunks
                .iter_mut()
                .find(|existing| existing.shape == change.shape && existing.coord == change.coord)
            {
                Some(existing) => existing.after = change.after,
                None => self.chunks.push(change),
            }
        }
        for change in later.volumes {
            match self.volumes.iter_mut().find(|existing| existing.shape == change.shape) {
                Some(existing) => existing.after = change.after,
                None => self.volumes.push(change),
            }
        }
        self.graph = match (self.graph.take(), later.graph) {
            (Some(first), Some(next)) => Some(GraphChange {
                before: first.before,
                after: next.after,
            }),
            (first, next) => first.or(next),
        };
        self.created.extend(later.created);
        self.materials = match (self.materials.take(), later.materials) {
            (Some(first), Some(next)) => Some(MaterialsChange {
                before: first.before,
                after: next.after,
            }),
            (first, next) => first.or(next),
        };
        self.selection = match (self.selection.take(), later.selection) {
            (Some((before, _)), Some((_, after))) => Some((before, after)),
            (first, next) => first.or(next),
        };
        self
    }

    fn restore(&self, scene: &mut Scene, direction: Direction) {
        for change in &self.chunks {
            let chunk = match direction {
                Direction::Back => change.before.as_ref(),
                Direction::Forward => change.after.as_ref(),
            };
            if let Some(shape) = scene.shape_mut(change.shape) {
                shape.replace_chunk(change.coord, chunk.map(Arc::clone));
            }
        }
        for change in &self.volumes {
            let volume = match direction {
                Direction::Back => change.before,
                Direction::Forward => change.after,
            };
            if let Some(shape) = scene.shape_mut(change.shape) {
                shape.set_volume(volume);
            }
        }
        if let Some(change) = &self.graph {
            scene.graph = match direction {
                Direction::Back => Arc::clone(&change.before),
                Direction::Forward => Arc::clone(&change.after),
            };
        }
        if let Some(materials) = &self.materials {
            let (palette, graphs) = match direction {
                Direction::Back => materials.before.clone(),
                Direction::Forward => materials.after.clone(),
            };
            scene.palette = palette;
            scene.material_graphs = graphs;
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Direction {
    Back,
    Forward,
}

/// Records the first state of everything it changes, so the change can become an [`Edit`].
#[derive(Debug)]
pub(crate) struct Recorder<'scene> {
    scene: &'scene mut Scene,
    graph_before: Option<Arc<Graph>>,
    chunks_before: HashMap<(ShapeId, ChunkCoord), Option<Arc<Chunk>>>,
    volumes_before: HashMap<ShapeId, Option<Volume>>,
    created: Vec<NodeId>,
}

impl<'scene> Recorder<'scene> {
    pub(crate) fn new(scene: &'scene mut Scene) -> Self {
        Self {
            scene,
            graph_before: None,
            chunks_before: HashMap::new(),
            volumes_before: HashMap::new(),
            created: Vec::new(),
        }
    }

    pub(crate) fn scene(&self) -> &Scene {
        self.scene
    }

    pub(crate) fn voxel(&self, shape: ShapeId, position: IVec3) -> Voxel {
        self.scene.shape(shape).and_then(|shape| shape.get(position))
    }

    pub(crate) fn set(&mut self, shape_id: ShapeId, position: IVec3, voxel: Voxel) {
        let Some(shape) = self.scene.shape_mut(shape_id) else {
            return;
        };
        if shape.get(position) == voxel {
            return;
        }
        let coord = ChunkCoord::of(position);
        self.volumes_before.entry(shape_id).or_insert_with(|| shape.volume());
        self.chunks_before
            .entry((shape_id, coord))
            .or_insert_with(|| shape.chunk(coord).map(Arc::clone));
        shape.set(position, voxel);
    }

    /// The node graph, ready to be changed; the state before the first call is what undo restores.
    pub(crate) fn graph(&mut self) -> &mut Graph {
        if self.graph_before.is_none() {
            self.graph_before = Some(Arc::clone(&self.scene.graph));
        }
        Arc::make_mut(&mut self.scene.graph)
    }

    /// Adds a Shape; Shapes are never removed, so an Edit that undoes the Model using it leaves it unused.
    pub(crate) fn add_shape(&mut self, shape: Shape) -> Option<ShapeId> {
        self.scene.add_shape(shape)
    }

    pub(crate) fn mark_created(&mut self, node: NodeId) {
        self.created.push(node);
    }

    /// The finished Edit, or `None` when nothing changed.
    pub(crate) fn finish(self, kind: EditKind) -> Option<Edit> {
        let graph = self.graph_before.map(|before| GraphChange {
            before,
            after: Arc::clone(&self.scene.graph),
        });
        let scene = self.scene;
        for shape in self.volumes_before.keys() {
            if let Some(shape) = scene.shape_mut(*shape) {
                shape.refresh_volume();
            }
        }
        let chunks: Vec<ChunkChange> = self
            .chunks_before
            .into_iter()
            .map(|((shape, coord), before)| ChunkChange {
                shape,
                coord,
                before,
                after: scene.shape(shape).and_then(|shape| shape.chunk(coord)).map(Arc::clone),
            })
            .collect();
        let volumes: Vec<VolumeChange> = self
            .volumes_before
            .into_iter()
            .map(|(shape, before)| VolumeChange {
                shape,
                before,
                after: scene.shape(shape).and_then(Shape::volume),
            })
            .collect();
        if graph.is_none() && chunks.is_empty() {
            return None;
        }
        Some(Edit {
            kind,
            graph,
            chunks,
            volumes,
            created: self.created,
            materials: None,
            selection: None,
        })
    }
}

/// Undo and redo stacks of [`Edit`]s, keeping at most `limit` undo steps.
#[derive(Debug, Clone)]
pub struct History {
    done: VecDeque<Edit>,
    undone: Vec<Edit>,
    limit: usize,
}

impl History {
    /// Empty History that remembers at most `limit` Edits.
    pub fn new(limit: usize) -> Self {
        Self {
            done: VecDeque::new(),
            undone: Vec::new(),
            limit: limit.max(1),
        }
    }

    /// Changes how many Edits are kept, dropping the oldest ones if needed.
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.max(1);
        self.trim();
    }

    /// Records an Edit that was just applied; this clears the redo stack.
    pub fn push(&mut self, edit: Edit) {
        self.undone.clear();
        self.done.push_back(edit);
        self.trim();
    }

    /// Reverts the latest Edit and returns it.
    pub fn undo(&mut self, scene: &mut Scene) -> Option<&Edit> {
        let edit = self.done.pop_back()?;
        edit.restore(scene, Direction::Back);
        self.undone.push(edit);
        self.undone.last()
    }

    /// Re-applies the latest undone Edit and returns it.
    pub fn redo(&mut self, scene: &mut Scene) -> Option<&Edit> {
        let edit = self.undone.pop()?;
        edit.restore(scene, Direction::Forward);
        self.done.push_back(edit);
        self.done.back()
    }

    /// Drops the latest undone Edit, so that redo can no longer apply it. For a gesture that was undone because it
    /// failed half way.
    pub fn forget_undone(&mut self) -> Option<Edit> {
        self.undone.pop()
    }

    /// Applied Edits, oldest first.
    pub fn done(&self) -> impl Iterator<Item = &Edit> {
        self.done.iter()
    }

    /// Undone Edits in the order redo would apply them.
    pub fn undone(&self) -> impl Iterator<Item = &Edit> {
        self.undone.iter().rev()
    }

    /// Whether there is an Edit to undo.
    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    /// Whether there is an Edit to redo.
    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    fn trim(&mut self) {
        while self.done.len() > self.limit {
            self.done.pop_front();
        }
    }
}

#[cfg(test)]
mod border_tests {
    use super::*;
    use crate::palette::ColorId;

    #[test]
    fn an_interior_change_touches_no_border() {
        let mut after = Chunk::empty();
        after.set(IVec3::new(5, 5, 5), Some(ColorId::FIRST));
        assert_eq!(Borders::changed(None, Some(&after)), Borders::NONE);
        assert_eq!(Borders::NONE.neighbour_offsets(), [] as [glam::IVec3; 0]);
    }

    #[test]
    fn a_face_voxel_reaches_one_neighbour_and_a_corner_voxel_seven() {
        let mut face = Chunk::empty();
        face.set(IVec3::new(0, 7, 7), Some(ColorId::FIRST));
        let offsets = Borders::changed(None, Some(&face)).neighbour_offsets();
        assert_eq!(offsets, vec![IVec3::new(-1, 0, 0)]);

        let mut corner = Chunk::empty();
        corner.set(IVec3::new(31, 31, 31), Some(ColorId::FIRST));
        assert_eq!(Borders::changed(None, Some(&corner)).neighbour_offsets().len(), 7);
    }

    #[test]
    fn an_unchanged_voxel_on_the_border_is_ignored() {
        let mut chunk = Chunk::empty();
        chunk.set(IVec3::new(0, 0, 0), Some(ColorId::FIRST));
        assert_eq!(Borders::changed(Some(&chunk), Some(&chunk.clone())), Borders::NONE);
    }
}
