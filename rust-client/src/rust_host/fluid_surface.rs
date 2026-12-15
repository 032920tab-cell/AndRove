//! Borrow the baked closed surface for both air and water calculations.
type V = [f64; 3];

pub(in crate::rust_host) struct Surface<'a> {
    vertices: &'a [serde_json::Value],
    pub(in crate::rust_host) triangles: &'a [serde_json::Value],
    rotation: [f64; 9],
    half: V,
}

impl<'a> Surface<'a> {
    pub(in crate::rust_host) fn new(
        w: &'a crate::rust_host::world::World,
        id: &str,
        rotation: [f64; 9],
        half: V,
    ) -> Option<Self> {
        let data = crate::rust_host::world::local_data(w, id)?;
        let get = |key| {
            data.local_overrides
                .get(key)
                .or_else(|| data.properties.get(key))
        };
        get("__MeshCovariance")?.as_array()?;
        let geo = get("CollisionGeometry")?;
        if geo["local_scaled"] != true {
            return None;
        }
        let vertices = geo["vertices"].as_array()?;
        let triangles = geo["triangles"].as_array()?;
        if triangles.is_empty() {
            return None;
        }
        Some(Self {
            vertices,
            triangles,
            rotation,
            half,
        })
    }

    fn vertex(&self, index: &serde_json::Value) -> Option<V> {
        let v = self.vertices.get(index.as_u64()? as usize)?;
        let local = [v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?];
        Some(std::array::from_fn(|i| {
            (0..3)
                .map(|j| self.rotation[3 * i + j] * local[j] * self.half[j] * 2.)
                .sum()
        }))
    }

    pub(in crate::rust_host) fn triangle(&self, tri: &serde_json::Value) -> Option<[V; 3]> {
        Some([
            self.vertex(&tri[0])?,
            self.vertex(&tri[1])?,
            self.vertex(&tri[2])?,
        ])
    }
}
