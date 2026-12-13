//! Local transforms have a numeric fast path. A JSON matrix costs several
//! allocations and twelve 32-byte Values. Keep exact f64 components until
//! a reader actually needs a borrowed JSON tree. Subsequent physics writes
//! reuse that tree's arrays so a reader never observes a stale cache.
use super::small_map::SmallMap;
use serde_json::{json, Map, Value as Json};
use std::borrow::Cow;
use std::cell::OnceCell;

type Vec3 = [f64; 3];
type Frame = (Vec3, [f64; 9]);

#[derive(Debug)]
struct Packed<T> {
    numbers: T,
    encoded: OnceCell<Json>,
}

impl<T> Packed<T> {
    fn new(numbers: T) -> Box<Self> {
        Box::new(Self {
            numbers,
            encoded: OnceCell::new(),
        })
    }
}

impl<T: Copy> Clone for Packed<T> {
    fn clone(&self) -> Self {
        // Actor forks and instance copies do not need the source's cache.
        Self {
            numbers: self.numbers,
            encoded: OnceCell::new(),
        }
    }
}

#[derive(Clone, Debug)]
enum Field {
    Raw(Json),
    Frame(Box<Packed<Frame>>),
    Vector(Box<Packed<Vec3>>),
    // Exact f32 triples fit alongside a lazy view in the existing slot.
    // Wider values (e.g. solver velocities) are never rounded to fit.
    Inline([f32; 3], OnceCell<Box<Json>>),
}

impl Field {
    fn json(&self) -> &Json {
        match self {
            Self::Raw(value) => value,
            Self::Frame(f) => f.encoded.get_or_init(|| {
                let (position, rotation) = f.numbers;
                json!({"$cframe":{"position":position,"rotation":rotation}})
            }),
            Self::Vector(v) => v.encoded.get_or_init(|| json!({"$vector3":v.numbers})),
            Self::Inline(xyz, cache) => {
                cache.get_or_init(|| Box::new(json!({"$vector3":xyz.map(f64::from)})))
            }
        }
    }
}

// Never canonicalize an incoming wire encoding, metadata, tagged number,
// or integer literal. On the raw path consumers can distinguish all of
// these from a canonical transform with floating point components.
fn floats<const N: usize>(value: &Json) -> Option<[f64; N]> {
    let input = value.as_array().filter(|a| a.len() == N)?;
    let mut numbers = [0.; N];
    for (out, n) in numbers.iter_mut().zip(input) {
        if !n.is_f64() {
            return None;
        }
        *out = n.as_f64().filter(|n| n.is_finite())?;
    }
    Some(numbers)
}

fn frame(value: &Json) -> Option<Frame> {
    let cf = value
        .as_object()
        .filter(|obj| obj.len() == 1)?
        .get("$cframe")?;
    let props = cf.as_object().filter(|obj| obj.len() == 2)?;
    Some((
        floats(props.get("position")?)?,
        floats(props.get("rotation")?)?,
    ))
}

fn vector(value: &Json) -> Option<Vec3> {
    let tag = value.as_object().filter(|obj| obj.len() == 1)?;
    floats(tag.get("$vector3")?)
}

fn fill<const N: usize>(array: &mut Json, values: [f64; N]) {
    // Only the encoder above can build these arrays; no mutable references
    // to their contents escape the map.
    for (item, n) in array.as_array_mut().unwrap().iter_mut().zip(values) {
        *item = Json::from(n);
    }
}

// Borrow a fixed list of common fields. Arbitrary script keys are owned
// by the instance, never added to a global pool.
fn name(key: &str) -> Cow<'static, str> {
    macro_rules! names {
        ($($name:literal),*) => {
            match key {
                $($name => Cow::Borrowed($name),)*
                _ => Cow::Owned(key.to_owned()),
            }
        }
    }
    names!(
        "CFrame",
        "Position",
        "Orientation",
        "Rotation",
        "Size",
        "Parent",
        "Name",
        "AssemblyLinearVelocity",
        "AssemblyAngularVelocity",
        "Anchored",
        "Color",
        "Transparency",
        "CanCollide",
        "CanTouch",
        "CanQuery",
        "Material",
        "Shape",
        "Value",
        "Massless",
        "CastShadow"
    )
}

#[derive(Clone, Default, Debug)]
pub struct Overrides {
    fields: SmallMap<Field, Cow<'static, str>>,
}

impl Overrides {
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.fields.get(key).map(Field::json)
    }

    /// Checking if a script actually moved a part must not build and
    /// retain four JSON trees per part. Noncanonical inputs still get
    /// the ordinary JSON comparison (including tagged number handling).
    pub(crate) fn matches(&self, key: &str, proposed: &Json) -> Option<bool> {
        let field = self.fields.get(key)?;
        let same = match field {
            Field::Frame(f) => frame(proposed).map(|next| f.numbers == next),
            Field::Vector(v) => vector(proposed).map(|next| v.numbers == next),
            Field::Inline(v, _) => vector(proposed).map(|next| v.map(f64::from) == next),
            Field::Raw(value) => Some(value == proposed),
        };
        Some(same.unwrap_or_else(|| field.json() == proposed))
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.fields.contains_key(key)
    }
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
    pub fn len(&self) -> usize {
        self.fields.len()
    }
    pub fn clear(&mut self) {
        self.fields.clear();
    }
    pub fn remove(&mut self, key: &str) {
        self.fields.remove(key);
    }
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.fields.keys().map(AsRef::as_ref)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Json)> {
        self.fields.iter().map(|(k, v)| (k.as_ref(), v.json()))
    }

    pub fn to_map(&self) -> Map<String, Json> {
        self.iter()
            .map(|(k, v)| (k.to_owned(), v.clone()))
            .collect()
    }

    pub(crate) fn packed_frame(&self) -> Option<Frame> {
        match self.fields.get("CFrame")? {
            Field::Frame(f) => Some(f.numbers),
            _ => None,
        }
    }

    pub(crate) fn packed_vector(&self, key: &str) -> Option<Vec3> {
        match self.fields.get(key)? {
            Field::Vector(v) => Some(v.numbers),
            Field::Inline(xyz, _) => Some(xyz.map(f64::from)),
            _ => None,
        }
    }

    pub fn insert(&mut self, key: String, value: Json) {
        if !self.pack(&key, &value) {
            self.fields.insert(key.into(), Field::Raw(value));
        }
    }

    /// Batch writes also keep the original JSON for a mutation journal.
    /// Avoid cloning it simply to unpack and free it.
    pub(crate) fn insert_ref(&mut self, key: &str, value: &Json) {
        if !self.pack(key, value) {
            self.fields.insert(name(key), Field::Raw(value.clone()));
        }
    }

    fn pack(&mut self, key: &str, value: &Json) -> bool {
        match key {
            "CFrame" => {
                if let Some((p, r)) = frame(value) {
                    self.write_frame(p, r);
                    return true;
                }
            }
            "Position"
            | "Orientation"
            | "Rotation"
            | "Size"
            | "AssemblyLinearVelocity"
            | "AssemblyAngularVelocity" => {
                if let Some(v) = vector(value) {
                    self.write_vector(key, v);
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    pub(crate) fn write_frame(&mut self, position: Vec3, rotation: [f64; 9]) {
        if let Some(Field::Frame(f)) = self.fields.get_mut("CFrame") {
            f.numbers = (position, rotation);
            if let Some(json) = f.encoded.get_mut() {
                let cf = &mut json["$cframe"];
                fill(&mut cf["position"], position);
                fill(&mut cf["rotation"], rotation);
            }
        } else {
            self.fields.insert(
                "CFrame".into(),
                Field::Frame(Packed::new((position, rotation))),
            );
        }
    }

    pub(crate) fn write_vector(&mut self, key: &str, xyz: Vec3) {
        let slot = self.fields.get_mut(key);
        if let Some(Field::Vector(v)) = slot {
            // Once upgraded by physics, keep the existing allocation.
            v.numbers = xyz;
            if let Some(json) = v.encoded.get_mut() {
                fill(&mut json["$vector3"], xyz);
            }
            return;
        }
        let small = xyz.map(|n| n as f32);
        let fits = small.map(f64::from) == xyz;
        if let Some(Field::Inline(old, cache)) = slot {
            if let Some(json) = cache.get_mut() {
                fill(&mut json["$vector3"], xyz);
            }
            if fits {
                *old = small;
            } else {
                let v = Packed::new(xyz);
                if let Some(json) = cache.take() {
                    let _ = v.encoded.set(*json);
                }
                *slot.unwrap() = Field::Vector(v);
            }
            return;
        }
        let value = if fits {
            Field::Inline(small, OnceCell::new())
        } else {
            Field::Vector(Packed::new(xyz))
        };
        self.fields.insert(name(key), value);
    }
}

impl std::ops::Index<&str> for Overrides {
    type Output = Json;
    fn index(&self, key: &str) -> &Json {
        self.get(key).expect("missing override")
    }
}

impl serde::Serialize for Overrides {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: [f64; 9] = [1., 0., 0., 0., 1., 0., 0., 0., 1.];

    #[test]
    fn inline_values_promote_without_rounding_or_reallocating_json() {
        let mut f = Overrides::default();
        let key = "AssemblyLinearVelocity";
        f.write_vector(key, [1., 2., -0.]);
        assert!(matches!(f.fields.get(key),Some(Field::Inline(_,cache)) if cache.get().is_none()));
        let ptr = f[key]["$vector3"].as_array().unwrap().as_ptr();
        assert!(f.packed_vector(key).unwrap()[2].is_sign_negative());
        for xyz in [
            [-4., 1., 0.1_f32 as f64],
            [0.1, 0.2, 1. + f64::EPSILON],
            [1., 2., 3.],
        ] {
            f.write_vector(key, xyz);
            assert_eq!(f.packed_vector(key), Some(xyz));
            assert_eq!(f[key]["$vector3"], json!(xyz));
            assert_eq!(f[key]["$vector3"].as_array().unwrap().as_ptr(), ptr);
        }
        assert!(matches!(f.fields.get(key), Some(Field::Vector(_))));
        assert!(matches!(f.fields.keys().next(), Some(Cow::Borrowed(_))));
        f.insert_ref("UserDefined", &json!("test"));
        assert!(matches!(f.fields.keys().last(), Some(Cow::Owned(_))));
    }

    #[test]
    fn comparing_poses_does_not_expand_number_arrays() {
        let mut f = Overrides::default();
        let mut cf = json!({"$cframe":{"position":[1.,2.,3.],"rotation":ID}});
        let mut speed = json!({"$vector3":[0.1,2.,-0.]});
        f.insert_ref("CFrame", &cf);
        f.insert_ref("AssemblyLinearVelocity", &speed);
        f.write_vector("Position", [1., 2., 3.]);
        assert_eq!(f.matches("CFrame", &cf), Some(true));
        assert_eq!(f.matches("AssemblyLinearVelocity", &speed), Some(true));
        assert_eq!(f.matches("Position", &speed), Some(false));
        cf["$cframe"]["rotation"][0] = json!(-1.);
        speed["$vector3"][0] = json!(0.2);
        assert_eq!(f.matches("CFrame", &cf), Some(false));
        assert_eq!(f.matches("AssemblyLinearVelocity", &speed), Some(false));
        assert_eq!(f.matches("Missing", &speed), None);
        assert!(f.fields.values().all(|field| match field {
            Field::Frame(v) => v.encoded.get().is_none(),
            Field::Vector(v) => v.encoded.get().is_none(),
            Field::Inline(_, cell) => cell.get().is_none(),
            Field::Raw(_) => false,
        }));
    }

    #[test]
    fn no_header_or_ordinary_property_growth() {
        use std::mem::size_of;
        assert_eq!(size_of::<Overrides>(), size_of::<SmallMap>());
        assert_eq!(size_of::<Field>(), size_of::<Json>());
        assert!(size_of::<super::super::world::NodeData>() <= 128);
    }

    #[test]
    fn exact_round_trip_after_reads_forks_and_updates() {
        let mut f = Overrides::default();
        let p = [0.1, -0., 1. + f64::EPSILON];
        f.write_frame(p, ID);
        f.write_vector("Size", p);
        f.insert("Order".into(), json!(42));
        let old = json!({"CFrame":{"$cframe":{"position":p, "rotation":ID}},
            "Size":{"$vector3":p}, "Order":42});
        assert_eq!(serde_json::to_string(&f).unwrap(), old.to_string());
        let mut clone = f.clone();
        assert!(
            matches!(clone.fields.get("CFrame"),Some(Field::Frame(v)) if v.encoded.get().is_none())
        );
        assert_eq!(clone.packed_frame(), Some((p, ID)));
        let updated = [4., 5., 6.];
        f.write_frame(updated, ID);
        f.write_vector("Size", updated);
        assert_eq!(serde_json::to_value(&clone).unwrap(), old);
        assert_eq!(f["CFrame"]["$cframe"]["position"], json!(updated));
        assert_eq!(f["Size"]["$vector3"], json!(updated));
        clone.remove("CFrame");
        assert!(clone.packed_frame().is_none() && clone.get("CFrame").is_none());
        assert_eq!(f.packed_frame(), Some((updated, ID)));
    }

    #[test]
    fn raw_encodings_are_never_normalized_or_truncated() {
        let mut f = Overrides::default();
        for cf in [
            json!({"$cframe":{"position":[0.,1.,2.], "rotation":ID,"other":true}}),
            json!({"$cframe":{"position":[0.,1.,2.], "rotation":ID},"meta":"a"}),
            json!({"$cframe":{"position":[0.,1.,2.], "rotation_id":2}}),
            json!({"$cframe":{"position":[0.,1.,2.], "rotation":"1234"}}),
            json!({"$cframe":{"position":[0.,1.,2.,4.], "rotation":ID}}),
            json!({"$cframe":{"position":[9007199254740993_u64,1.,2.], "rotation":ID}}),
            json!({"$cframe":{"position":[0.,1.,{"$number":"inf"}], "rotation":ID}}),
        ] {
            f.write_frame([0.; 3], ID);
            f.insert_ref("CFrame", &cf);
            assert!(f.packed_frame().is_none());
            assert_eq!(f["CFrame"], cf);
        }
        for v in [
            json!({"$vector3":[1,2,3]}),
            json!({"$vector3":[1.,2.]}),
            json!({"$vector3":[1.,2.,3.],"extra":0}),
            json!([1., 2., 3.]),
        ] {
            f.write_vector("Size", [0.; 3]);
            f.insert_ref("Size", &v);
            assert!(f.packed_vector("Size").is_none());
            assert_eq!(f["Size"], v);
        }
    }
}
