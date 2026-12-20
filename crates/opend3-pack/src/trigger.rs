//! Named scene triggers on the navigation plane. Only explicit, positive
//! dimensions on a recognized marker qualify for automatic activation.
use game_kit_pack::binio::{BinReader, BinWriter};
use opend3_formats::markerset::Marker;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TriggerShape {
    Circle(f32),
    Rectangle { half: [f32; 2], yaw: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TriggerVolume {
    /// Positive for a tile-relative trigger. Fixed map coordinates use -1.
    pub scene: i32,
    pub center: [f32; 3],
    pub shape: TriggerShape,
}

impl TriggerVolume {
    pub(crate) fn from_marker(
        actor: &str,
        marker: &Marker,
        center: [f32; 3],
        scene: i32,
    ) -> Option<Self> {
        let dimension = |key| {
            let mut values = marker.tags.iter().filter(|t| t.1 == key);
            let &(kind, _, raw) = values.next()?;
            let value = f32::from_bits(raw);
            (kind == 1 && values.next().is_none() && value.is_finite() && value > 0.)
                .then_some(value)
        };
        let actor = actor.split_ascii_whitespace().next()?.to_ascii_lowercase();
        let shape = match actor.as_str() {
            "spheretrigger" | "proximitytrigger" if marker.tag(0x81000).is_some() => {
                TriggerShape::Circle(dimension(0x81000)?)
            }
            "boxtrigger" | "triggerboxoneshot" | "proximitytrigger" => {
                let [x, y, z, w] = marker.quat_xyzw;
                if ![x, y, z, w].into_iter().all(f32::is_finite)
                    || x.abs() > 0.001
                    || y.abs() > 0.001
                    || (z * z + w * w - 1.).abs() > 0.001
                {
                    return None;
                }
                TriggerShape::Rectangle {
                    half: [dimension(0x80004)? * 0.5, dimension(0x80005)? * 0.5],
                    yaw: 2. * z.atan2(w),
                }
            }
            _ => return None,
        };
        let volume = Self {
            scene,
            center,
            shape,
        };
        volume.valid().then_some(volume)
    }

    fn valid(&self) -> bool {
        (self.scene == -1 || self.scene > 0)
            && self.center.into_iter().all(f32::is_finite)
            && match self.shape {
                TriggerShape::Circle(r) => r.is_finite() && r > 0. && (r * r).is_finite(),
                TriggerShape::Rectangle { half, yaw } => {
                    yaw.is_finite() && half.into_iter().all(|v| v.is_finite() && v > 0.)
                }
            }
    }

    /// Only the actual layout can supply an origin for a procedural marker.
    pub fn translated(mut self, offset: [f32; 2]) -> Self {
        self.center[0] += offset[0];
        self.center[1] += offset[1];
        self.scene = -1;
        self
    }

    pub fn contains(&self, point: [f32; 3]) -> bool {
        if self.scene != -1 || !point.into_iter().all(f32::is_finite) {
            return false;
        }
        let (x, y) = (point[0] - self.center[0], point[1] - self.center[1]);
        match self.shape {
            TriggerShape::Circle(r) => x * x + y * y <= r * r,
            TriggerShape::Rectangle { half, yaw } => {
                let (s, c) = yaw.sin_cos();
                (x * c + y * s).abs() <= half[0] && (y * c - x * s).abs() <= half[1]
            }
        }
    }

    pub(crate) fn write(self, w: &mut BinWriter) {
        w.write_i32(self.scene);
        for n in self.center {
            w.write_f32(n);
        }
        match self.shape {
            TriggerShape::Circle(r) => {
                w.write_u8(1);
                w.write_f32(r);
            }
            TriggerShape::Rectangle { half, yaw } => {
                w.write_u8(2);
                w.write_f32(half[0]);
                w.write_f32(half[1]);
                w.write_f32(yaw);
            }
        }
    }

    pub(crate) fn read(r: &mut BinReader<'_>) -> Option<Self> {
        let scene = r.read_i32().ok()?;
        let center = [r.read_f32().ok()?, r.read_f32().ok()?, r.read_f32().ok()?];
        let shape = match r.read_u8().ok()? {
            1 => TriggerShape::Circle(r.read_f32().ok()?),
            2 => TriggerShape::Rectangle {
                half: [r.read_f32().ok()?, r.read_f32().ok()?],
                yaw: r.read_f32().ok()?,
            },
            _ => return None,
        };
        let volume = Self {
            scene,
            center,
            shape,
        };
        volume.valid().then_some(volume)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn marker() -> Marker {
        Marker {
            name: "arrival".into(),
            marker_type: 0,
            quat_xyzw: [0., 0., 0., 1.],
            pos: [10., 20., 3.],
            sno_group: 1,
            sno_id: 1,
            scale: 1.,
            tags: vec![],
        }
    }
    #[test]
    fn radius_needs_a_positive_typed_tag_and_an_instantiated_scene() {
        let mut m = marker();
        let parse =
            |m: &Marker| TriggerVolume::from_marker("SphereTrigger (One Shot)", m, m.pos, 7);
        for (kind, value) in [
            (1, 0.),
            (1, -2.),
            (1, f32::NAN),
            (1, f32::INFINITY),
            (0, 10.),
        ] {
            m.tags = vec![(kind, 0x81000, value.to_bits())];
            assert!(parse(&m).is_none());
        }
        m.tags = vec![(1, 0x81000, 5_f32.to_bits())];
        let zone = parse(&m).unwrap();
        assert!(!zone.contains(m.pos));
        let zone = zone.translated([100., -5.]);
        assert!(zone.contains([113., 19., 3.]));
        assert!(!zone.contains([113.1, 19., 3.]));
        assert!(!zone.contains([f32::NAN, 15., 3.]));
        assert!(TriggerVolume::from_marker("QuestGiver", &m, m.pos, -1).is_none());
        m.tags.push(m.tags[0]);
        assert!(parse(&m).is_none());
    }
    #[test]
    fn rotated_rectangles_use_both_dimensions_and_local_axes() {
        let mut m = marker();
        m.tags = vec![(1, 0x80004, 20_f32.to_bits())];
        assert!(TriggerVolume::from_marker("BoxTrigger", &m, m.pos, -1).is_none());
        m.tags.push((1, 0x80005, 4_f32.to_bits()));
        let q = std::f32::consts::FRAC_1_SQRT_2;
        m.quat_xyzw = [0., 0., q, q];
        let z = TriggerVolume::from_marker("TriggerBoxOneShot", &m, m.pos, -1).unwrap();
        assert!(z.contains([10., 29., 3.]));
        assert!(!z.contains([13., 20., 3.]));
        let mut w = BinWriter::with_capacity(40);
        z.write(&mut w);
        let bytes = w.into_bytes();
        assert_eq!(TriggerVolume::read(&mut BinReader::new(&bytes)), Some(z));
        for i in 0..bytes.len() {
            assert!(TriggerVolume::read(&mut BinReader::new(&bytes[..i])).is_none());
        }
    }
}
