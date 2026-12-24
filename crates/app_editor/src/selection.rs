/// A virtual shape inside bhkPhysicsSystem data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollisionShapeSelection {
    pub nif_id: String,
    pub block_id: usize,
    pub body_id: i64,
    pub shape_index: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub nif_id: Option<String>,
    /// A block id, or `HEADER_BLOCK_ID` for the NIF header row.
    pub block_id: Option<i64>,
    pub collision_shape: Option<CollisionShapeSelection>,
    /// `(BSConnectPoint::Parents block, point index)`.
    pub connect_point: Option<(usize, usize)>,
}

impl Selection {
    pub fn select(&mut self, nif_id: &str, block_id: i64) {
        *self = Self { nif_id: Some(nif_id.to_owned()), block_id: Some(block_id), ..Default::default() };
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_block(&self, nif_id: &str, block_id: usize) -> bool {
        self.nif_id.as_deref() == Some(nif_id) && self.block_id == Some(block_id as i64)
    }
}
