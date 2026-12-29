//! The set of maps an object's paint is baked into, in both paint modes.

use crate::material::{Lit, Surface};
use crate::normal::NEUTRAL;
use crate::relief::normal_stretch;
use crate::{BakeStats, Baker, Channel, bake_channel, color, material};
use fm_scene::Object;
use fm_scene::paint::{
    Finish, FinishOverride, MapSet, Maps, PaintMode, Rgba, SurfaceOverride, Texture,
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Occlusion, roughness and metallic of [`Surface::MATTE`] in the open.
const MATTE: [u8; 4] = [255, 255, 0, 255];
const DARK: [u8; 4] = [0, 0, 0, 255];

/// The maps of the object's current version, in both paint modes. Those baked through the
/// UVs are cached on the object.
pub fn baked_maps(o: &Object) -> Arc<MapSet> {
    if o.state.paint.mode == PaintMode::Palette {
        return Arc::new(palette_maps(o));
    }
    let mut cache = o.bake_cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((v, m)) = cache.as_ref()
        && *v == o.version
    {
        return m.clone();
    }
    let (m, _) = bake_maps(o);
    *cache = Some((o.version, m.clone()));
    m
}

/// The color texture of [`baked_maps`].
pub fn baked(o: &Object) -> Arc<Texture> {
    baked_maps(o).color.clone()
}

/// Bake the texture-mode maps now (refreshing the cache) and return the statistics too.
pub fn bake_with_stats(o: &Object) -> (Arc<MapSet>, BakeStats) {
    let (m, s) = bake_maps(o);
    *o.bake_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((o.version, m.clone()));
    (m, s)
}

fn bake_maps(o: &Object) -> (Arc<MapSet>, BakeStats) {
    let b = Baker::new(o, o.state.paint.resolution);
    (Arc::new(b.maps(o.state.paint.padding)), b.stats)
}

/// One channel of the object's textures at its own resolution, as an image to look at.
pub fn channel_texture(o: &Object, channel: Channel) -> Arc<Texture> {
    match channel {
        Channel::Edges | Channel::Ao => {
            let p = &o.state.paint;
            Arc::new(bake_channel(o, p.resolution, p.padding, channel).0)
        }
        Channel::Height => Arc::new(height_texture(o).0),
        _ => part(&baked_maps(o), channel),
    }
}

/// The heights of the object's surface at its own resolution, as an image to look at (see
/// [`Channel::Height`]), and the largest height or depth in world meters: that of its
/// white, or of its black. 0 when the maps show no relief.
pub fn height_texture(o: &Object) -> (Texture, f32) {
    let p = &o.state.paint;
    Baker::new(o, p.resolution).heights(p.padding)
}

/// The image of `channel` in `maps`: the components of `orm` in grey, uniform when they are
/// plain factors. Channels that are not a part of the maps give the color.
pub(crate) fn part(maps: &MapSet, channel: Channel) -> Arc<Texture> {
    let image = |f: &dyn Fn(usize) -> [u8; 4]| {
        Arc::new(Texture {
            width: maps.color.width,
            height: maps.color.height,
            rgba: (0..maps.color.rgba.len()).map(f).collect(),
        })
    };
    let grey = |k: usize, uniform: f32| {
        image(&|i| {
            let orm = maps.orm.as_ref().map(|t| t.rgba[i][k]);
            let v = orm.unwrap_or(color::unit(uniform));
            [v, v, v, 255]
        })
    };
    match channel {
        Channel::Occlusion => grey(0, 1.0),
        Channel::Roughness => grey(1, maps.roughness),
        Channel::Metallic => grey(2, maps.metallic),
        Channel::Emissive => match &maps.emissive {
            Some(t) => t.clone(),
            None => image(&|_| DARK),
        },
        Channel::Normal => match &maps.normal {
            Some(t) => t.clone(),
            None => image(&|_| NEUTRAL),
        },
        Channel::Color | Channel::Edges | Channel::Ao | Channel::Height => maps.color.clone(),
    }
}

impl Baker<'_> {
    /// See [`height_texture`].
    pub(crate) fn heights(&self, padding: u32) -> (Texture, f32) {
        let heights = self.shade(
            0.0,
            |mc, fc, s| {
                let Some(r) = &mc.relief else { return 0.0 };
                let world = r.at(s.face, s.local).local / normal_stretch(fc.world, fc.normal);
                if world.is_finite() { world } else { 0.0 }
            },
            |v| (!v.is_empty()).then(|| v.iter().sum::<f32>() / v.len() as f32),
        );
        let largest = heights.iter().fold(0.0f32, |m, h| m.max(h.abs()));
        let grey = |h: &f32| {
            let v = if largest > 0.0 { h / largest } else { 0.0 };
            let v = (128.0 + 127.0 * v).round() as u8;
            [v, v, v, 255]
        };
        let rgba = heights.iter().map(grey).collect();
        (self.texture(rgba, grey(&0.0), padding), largest)
    }

    /// All the maps, from the same samples.
    pub(crate) fn maps(&self, padding: u32) -> MapSet {
        if self.o.state.paint.maps == Maps::Color {
            return MapSet::plain(Arc::new(self.color(padding)));
        }
        let blank = Lit {
            color: Rgba::UNPAINTED.0,
            open: 1.0,
            surface: Surface::MATTE,
        };
        let ao = self.ao();
        let texels = self.shade(
            blank,
            |mc, fc, s| material::lit(mc, fc, s, ao.at(s)),
            Lit::average,
        );
        let map = |blank, f: &dyn Fn(&Lit) -> [u8; 4]| {
            self.texture(texels.iter().map(f).collect(), blank, padding)
        };
        // Texel (0,0) counts for the faces it is reserved for, if there are any.
        let corner = self.corner_free && self.stats.faces_without_uvs > 0;
        let reserved = self.corner_free as usize;
        let shown = texels.iter().zip(&self.covered).skip(reserved);
        let shown = shown.filter_map(|(t, covered)| covered.then_some(t));
        let set = assemble(
            map(blank.color, &|t| t.color),
            shown.chain(corner.then_some(&blank)),
            || map(MATTE, &Lit::orm),
            |strength| map(DARK, &|t| glow(&t.surface, strength)),
        );
        MapSet {
            normal: self.normals(padding).map(Arc::new),
            ..set
        }
    }
}

/// Emitted light over `strength`, as the texture holds it.
fn glow(s: &Surface, strength: f32) -> [u8; 4] {
    let [r, g, b] = (s.emissive / strength).to_array().map(color::srgb);
    [r, g, b, 255]
}

/// The set of the maps that something shows. `shown` is what faces can sample; a material
/// that is the same everywhere becomes factors, and light that nothing emits is left out.
fn assemble<'a>(
    color: Texture,
    shown: impl Iterator<Item = &'a Lit>,
    orm: impl FnOnce() -> Texture,
    emissive: impl FnOnce(f32) -> Texture,
) -> MapSet {
    let mut first = None;
    let (mut uniform, mut occlusion, mut peak) = (true, false, 0.0f32);
    for t in shown {
        let v = (t.surface.metallic, t.surface.roughness);
        uniform &= *first.get_or_insert(v) == v;
        occlusion |= t.orm()[0] < 255;
        peak = peak.max(t.surface.emissive.max_element());
    }
    let orm = (occlusion || !uniform).then(|| Arc::new(orm()));
    let (metallic, roughness) = match (&orm, first) {
        (Some(_), _) => (1.0, 1.0),
        (None, Some(v)) => v,
        (None, None) => (Surface::MATTE.metallic, Surface::MATTE.roughness),
    };
    let strength = peak.max(1.0);
    MapSet {
        orm,
        emissive: (peak > 0.0).then(|| Arc::new(emissive(strength))),
        occlusion,
        metallic,
        roughness,
        emissive_strength: strength,
        ..MapSet::plain(Arc::new(color))
    }
}

/// The maps of palette mode: the palette's layout, one material per cell. Entries that no
/// face uses have a cell, but do not decide which maps there are.
fn palette_maps(o: &Object) -> MapSet {
    let p = &o.state.paint;
    let color = p.palette_texture();
    if p.maps == Maps::Color {
        return MapSet::plain(Arc::new(color));
    }
    let cell = |slot: Option<u16>| Lit {
        color: p.face_color(slot).0,
        open: 1.0,
        surface: slot
            .and_then(|i| p.palette_surface.get(&i))
            .map_or(Surface::MATTE, entry_surface),
    };
    let slots: BTreeSet<Option<u16>> = o
        .state
        .meshes
        .values()
        .flat_map(|m| m.faces().map(|(_, f)| f.paint))
        .collect();
    let used: Vec<Lit> = slots.into_iter().map(cell).collect();
    assemble(
        color,
        used.iter(),
        || p.swatches(MATTE, |i| cell(Some(i)).orm()),
        |strength| p.swatches(DARK, |i| glow(&cell(Some(i)).surface, strength)),
    )
}

/// Entries do not follow the finish of the object, which is for texture mode.
fn entry_surface(s: &SurfaceOverride) -> Surface {
    let ov = FinishOverride {
        surface: *s,
        ..Default::default()
    };
    Surface::new(&Finish::default().resolve(&ov).surface).bounded()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use crate::{Channel, bake, bake_channel, color, thin_edge_nodes};
    use fm_core::FaceId;
    use fm_scene::Object;
    use fm_scene::decal::{Decal, DecalFill, DecalGeom, DecalShape};
    use fm_scene::paint::{
        BevelCurve, Maps, PaintData, PaintKind, PaintMode, PaintOp, PaintSpace, PatternKind, Rgba,
        SurfaceOverride, Texture,
    };
    use glam::{Mat4, Vec2, Vec3};
    use std::sync::Arc;

    const TOP: Vec3 = Vec3::Y;

    fn pbr(mut o: Object) -> Object {
        o.state.paint.maps = Maps::Pbr;
        o.state.paint.resolution = 256;
        o
    }

    fn top(o: &Object) -> FaceId {
        face_near(o, Vec3::Y, TOP)
    }

    fn edit_face(o: &mut Object, f: FaceId, edit: impl FnOnce(&mut fm_core::Face)) {
        let mid = o.node(o.root()).mesh.unwrap();
        let m = Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap());
        edit(m.face_mut(f).unwrap());
        o.version += 1;
    }

    /// Fill `f` with its own operation of surface `s`.
    fn with_surface(o: &mut Object, f: FaceId, s: SurfaceOverride) {
        let mut op = PaintOp::new(None, PaintKind::Fill { color: Rgba(GREY) });
        op.finish.surface = s;
        o.state.paint.ops.push(op);
        let slot = o.state.paint.ops.len() as u16 - 1;
        edit_face(o, f, |x| x.paint = Some(slot));
    }

    fn glow(c: [u8; 3], strength: f32) -> SurfaceOverride {
        SurfaceOverride {
            emissive: Some(Rgba([c[0], c[1], c[2], 255])),
            emissive_strength: Some(strength),
            ..Default::default()
        }
    }

    fn metal(metallic: f32) -> SurfaceOverride {
        SurfaceOverride {
            metallic: Some(metallic),
            ..Default::default()
        }
    }

    /// A square of half side `h` on top of the cube, with a material and maybe a fill.
    fn square(o: &Object, h: f32, fill: Option<DecalFill>, surface: SurfaceOverride) -> Decal {
        Decal {
            name: "square".into(),
            mesh: o.node(o.root()).mesh.unwrap(),
            // x right, y up in the drawing; z out of the face, which looks along +Y.
            to_decal: Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                * Mat4::from_translation(-TOP),
            mirrored: None,
            depth: 0.1,
            max_angle: 80.0,
            shapes: vec![DecalShape {
                id: None,
                geom: DecalGeom::Polygon {
                    points: [[-h, -h], [h, -h], [h, h], [-h, h]]
                        .map(Vec2::from)
                        .to_vec(),
                },
                fill,
                opacity: 1.0,
                softness: 0.0,
                clip: None,
                flip: true,
                height: 0.0,
                bevel: 0.0,
                bevel_curve: BevelCurve::Smoothstep,
                surface,
            }],
        }
    }

    #[test]
    fn uniform_material_needs_no_texture() {
        let mut o = pbr(cube());
        o.state.paint.finish.surface.metallic = 1.0;
        o.state.paint.finish.surface.roughness = 0.3;
        let m = baked_maps(&o);
        assert_eq!(m.orm, None);
        assert_eq!((m.metallic, m.roughness), (1.0, 0.3));
        assert!(!m.occlusion && m.normal.is_none() && m.emissive.is_none());
        assert_eq!(m.emissive_strength, 1.0);
        // An island over texel (0,0) does not change that.
        let f = top(&o);
        edit_face(&mut o, f, |x| {
            let uv = x.uvs.as_mut().unwrap();
            let lo = uv.iter().fold(Vec2::ONE, |a, b| a.min(*b));
            uv.iter_mut().for_each(|p| *p -= lo);
        });
        let m = baked_maps(&o);
        assert_eq!((m.orm.clone(), m.metallic), (None, 1.0));
    }

    #[test]
    fn faces_without_uvs_stay_matte() {
        let mut o = pbr(cube());
        o.state.paint.finish.surface.metallic = 1.0;
        o.state.paint.finish.surface.roughness = 0.3;
        let (bare, painted) = (top(&o), face_near(&o, Vec3::X, Vec3::X));
        edit_face(&mut o, bare, |x| x.uvs = None);
        let m = baked_maps(&o);
        let orm = m.orm.as_ref().unwrap();
        assert_eq!(orm.rgba[0], MATTE);
        assert_eq!(texel(&o, orm, painted, Vec3::X), [255, 77, 255, 255]);
        assert_eq!((m.metallic, m.roughness, m.occlusion), (1.0, 1.0, false));
    }

    #[test]
    fn occlusion_leaves_the_color() {
        let mut o = pbr(l_shape());
        o.state.paint.finish.ao.strength = 1.0;
        let m = baked_maps(&o);
        let f = face_near(&o, Vec3::Y, Vec3::new(-0.5, 0.5, 0.0));
        let (inner, open) = (Vec3::new(-0.05, 0.5, 0.0), Vec3::new(-0.9, 0.5, 0.0));
        assert_eq!(texel(&o, &m.color, f, inner), GREY);
        let orm = m.orm.as_ref().unwrap();
        assert!(m.occlusion);
        assert!(texel(&o, orm, f, inner)[0] < 200);
        assert_eq!(texel(&o, orm, f, open), MATTE);
        // A crease adds to it, without darkening the color either.
        let before = texel(&o, orm, f, Vec3::new(-0.03, 0.5, 0.0))[0];
        let e = &mut o.state.paint.finish.edges;
        (e.crease, e.width, e.irregularity) = (0.5, 0.1, 0.0);
        o.version += 1;
        let m = baked_maps(&o);
        let after = texel(&o, m.orm.as_ref().unwrap(), f, Vec3::new(-0.03, 0.5, 0.0))[0];
        assert!(after.abs_diff(before / 2) <= 1, "{before} {after}");
        assert_eq!(texel(&o, &m.color, f, Vec3::new(-0.03, 0.5, 0.0)), GREY);
    }

    #[test]
    fn wear_shows_metal_on_edges() {
        let mut o = pbr(cube());
        // The highlight is painted light: these maps ignore it.
        hard_edges(&mut o, 0.1);
        o.state.paint.finish.edges.wear = 1.0;
        o.state.paint.finish.surface = fm_scene::paint::SurfaceFinish {
            emissive: Rgba([255, 0, 0, 255]),
            ..Default::default()
        };
        let m = baked_maps(&o);
        let (f, edge) = (top(&o), Vec3::new(0.0, 1.0, 0.97));
        let orm = m.orm.as_ref().unwrap();
        assert_eq!(texel(&o, orm, f, edge), [255, 89, 255, 255]);
        assert_eq!(texel(&o, orm, f, TOP), MATTE);
        let tint = o.state.paint.finish.edges.wear_tint;
        assert_eq!(texel(&o, &m.color, f, edge), tint.0);
        assert_eq!(texel(&o, &m.color, f, TOP), GREY);
        let glow = m.emissive.as_ref().unwrap();
        assert_eq!(texel(&o, glow, f, edge), [0, 0, 0, 255]);
        assert_eq!(texel(&o, glow, f, TOP), [255, 0, 0, 255]);

        let (e, _) = bake_channel(&o, 256, 2, Channel::Edges);
        assert_eq!(texel(&o, &e, f, edge)[0], 255);
        o.state.paint.finish.edges.wear = 0.0;
        o.version += 1;
        let m = baked_maps(&o);
        assert_eq!(texel(&o, &m.color, f, edge), GREY);
        let (e, _) = bake_channel(&o, 256, 2, Channel::Edges);
        assert_eq!(texel(&o, &e, f, edge)[0], 128);
    }

    #[test]
    fn thin_bands_follow_the_wear() {
        let mut o = pbr(cube());
        hard_edges(&mut o, 0.001);
        assert!(thin_edge_nodes(&o).is_empty(), "a highlight is not shown");
        o.state.paint.finish.edges.wear = 0.5;
        assert_eq!(thin_edge_nodes(&o), ["t"]);
        o.state.paint.maps = Maps::Color;
        o.state.paint.finish.edges.highlight = 0.0;
        assert!(thin_edge_nodes(&o).is_empty(), "wear is not shown");
    }

    #[test]
    fn joints_are_not_metal() {
        let mut o = pbr(cube());
        let gap_color = Rgba([9, 9, 9, 255]);
        o.state.paint.ops[0].kind = PaintKind::Pattern {
            pattern: PatternKind::Tiles,
            size: Vec2::splat(0.5),
            gap: 0.1,
            gap_color,
            colors: vec![Rgba(GREY)],
            grain: 0.0,
            offset: None,
            axis: Vec3::X,
            space: PaintSpace::Local,
            seed: 1,
        };
        o.state.paint.finish.surface.metallic = 1.0;
        o.state.paint.finish.surface.roughness = 0.0;
        // The noise belongs to the metal, not to what fills the joints.
        o.state.paint.finish.surface.roughness_variation = 0.5;
        o.state.paint.finish.surface.emissive = Rgba([255, 0, 0, 255]);
        let m = baked_maps(&o);
        let (f, orm) = (top(&o), m.orm.as_ref().unwrap());
        let (gap, cell) = (Vec3::new(0.0, 1.0, 0.25), Vec3::new(0.25, 1.0, 0.25));
        assert_eq!(texel(&o, orm, f, gap), MATTE);
        assert_eq!(texel(&o, orm, f, cell)[2], 255);
        let glow = m.emissive.as_ref().unwrap();
        assert_eq!(texel(&o, glow, f, gap), DARK, "nor do they glow");
        assert_eq!(texel(&o, glow, f, cell), [255, 0, 0, 255]);
        assert_eq!(texel(&o, &m.color, f, gap), gap_color.0);
        assert_eq!(texel(&o, &m.color, f, cell), GREY);
    }

    #[test]
    fn roughness_varies_around_its_value() {
        let mut o = pbr(cube());
        let s = &mut o.state.paint.finish.surface;
        (s.roughness, s.roughness_variation) = (0.5, 0.2);
        o.state.paint.finish.variation.scale = 0.2;
        let m = baked_maps(&o);
        let g: Vec<u8> = m.orm.as_ref().unwrap().rgba.iter().map(|p| p[1]).collect();
        let g = || g.iter().filter(|v| **v != 255);
        let (lo, hi) = (*g().min().unwrap(), *g().max().unwrap());
        assert!(
            (76..120).contains(&lo) && (135..180).contains(&hi),
            "{lo} {hi}"
        );
    }

    #[test]
    fn emissive_is_scaled_by_the_strongest() {
        let mut o = pbr(cube());
        let (a, b, dark) = (top(&o), face_near(&o, Vec3::X, Vec3::X), Vec3::Z);
        with_surface(&mut o, a, glow([255, 128, 0], 1.0));
        with_surface(&mut o, b, glow([255, 128, 0], 4.0));
        let m = baked_maps(&o);
        assert_eq!(m.emissive_strength, 4.0);
        let t = m.emissive.as_ref().unwrap();
        let (weak, strong) = (texel(&o, t, a, TOP), texel(&o, t, b, Vec3::X));
        assert_eq!(strong, [255, 128, 0, 255]);
        for k in 0..3 {
            let d = color::linear(weak[k]) * 4.0 - color::linear(strong[k]);
            assert!(d.abs() < 4.0 / 255.0, "{weak:?} {strong:?}");
        }
        assert!((color::linear(weak[0]) - 0.25).abs() < 1.0 / 255.0);
        let f = face_near(&o, dark, dark);
        assert_eq!(texel(&o, t, f, dark), [0, 0, 0, 255]);
        assert_eq!(t.rgba[0], [0, 0, 0, 255]);
        // A dim light keeps the scale of the color.
        o.state.paint.ops[2].finish.surface = glow([255, 128, 0], 0.5);
        o.version += 1;
        assert_eq!(baked_maps(&o).emissive_strength, 1.0);
    }

    #[test]
    fn borders_average_linear_values() {
        // Two faces of a plane share its middle line, off the texel grid.
        let mut o = object_from(|m| {
            fm_core::primitives::create_plane(m, Mat4::IDENTITY, [2.0, 2.0], [2, 1]).unwrap();
        });
        fill_all(&mut o, GREY);
        let mid = o.node(o.root()).mesh.unwrap();
        let m = Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap());
        for f in m.face_ids() {
            let pts = m.face_points(m.face(f).unwrap());
            // 64 px: the line x = 0 falls in the middle of the texels of column 32.
            let uv = pts
                .iter()
                .map(|p| Vec2::new(32.5 + p.x * 20.0, 32.0 + p.z * 20.0) / 64.0);
            m.face_mut(f).unwrap().uvs = Some(uv.collect());
        }
        let right = face_near(&o, Vec3::Y, Vec3::X);
        with_surface(
            &mut o,
            right,
            SurfaceOverride {
                metallic: Some(1.0),
                ..glow([255, 255, 255], 1.0)
            },
        );
        let mut o = pbr(o);
        o.state.paint.resolution = 64;
        let m = baked_maps(&o);
        let at = |t: &Texture| t.rgba[32 * 64 + 32];
        assert_eq!(at(m.orm.as_ref().unwrap())[2], 128);
        assert_eq!(at(m.emissive.as_ref().unwrap())[0], 188, "half the light");
    }

    #[test]
    fn decals_bring_their_material() {
        let mut o = pbr(cube());
        let f = top(&o);
        // On an unpainted face too.
        edit_face(&mut o, f, |x| x.paint = None);
        let mut d = square(&o, 0.3, None, metal(1.0));
        d.shapes[0].surface.emissive = Some(Rgba([0, 255, 0, 255]));
        d.shapes[0].opacity = 0.5;
        o.state.paint.decals = vec![d];
        o.state.paint.finish.surface.metallic = 1.0;
        let m = baked_maps(&o);
        let orm = m.orm.as_ref().unwrap();
        let (side, out) = (face_near(&o, Vec3::X, Vec3::X), Vec3::new(0.6, 1.0, 0.0));
        assert_eq!(texel(&o, orm, f, TOP), [255, 255, 128, 255]);
        assert_eq!(texel(&o, orm, f, out), MATTE);
        assert_eq!(texel(&o, orm, side, Vec3::X), [255, 255, 255, 255]);
        let glow = m.emissive.as_ref().unwrap();
        assert_eq!(texel(&o, glow, f, TOP), [0, 188, 0, 255]);
        assert_eq!(texel(&o, &m.color, f, TOP), Rgba::UNPAINTED.0);
        assert_eq!(texel(&o, &m.color, f, out), Rgba::UNPAINTED.0);

        // A fill alone leaves the material.
        let red = Rgba([200, 0, 0, 255]);
        let d = square(&o, 0.3, Some(DecalFill::Flat(red)), Default::default());
        o.state.paint.decals = vec![d];
        o.version += 1;
        let m = baked_maps(&o);
        assert_eq!(texel(&o, &m.color, f, TOP), red.0);
        assert_eq!(texel(&o, m.orm.as_ref().unwrap(), f, TOP), MATTE);
    }

    #[test]
    fn a_decal_brings_its_material_over_a_joint() {
        let mut o = pbr(cube());
        o.state.paint.ops[0].kind = PaintKind::Pattern {
            pattern: PatternKind::Tiles,
            size: Vec2::splat(0.5),
            gap: 0.1,
            gap_color: Rgba([9, 9, 9, 255]),
            colors: vec![Rgba(GREY)],
            grain: 0.0,
            offset: None,
            axis: Vec3::X,
            space: PaintSpace::Local,
            seed: 1,
        };
        o.state.paint.decals = vec![square(&o, 0.4, None, metal(1.0))];
        let m = baked_maps(&o);
        let (f, joint) = (top(&o), Vec3::new(0.0, 1.0, 0.25));
        let orm = m.orm.as_ref().unwrap();
        assert_eq!(texel(&o, orm, f, joint), [255, 255, 255, 255]);
        assert_eq!(texel(&o, &m.color, f, joint), [9, 9, 9, 255]);
    }

    /// The cube with an engraved square of half side 0.4 on its top, as deep as its bevel.
    fn engraved(height: f32) -> Object {
        let mut o = pbr(cube());
        let mut d = square(&o, 0.4, None, Default::default());
        (d.shapes[0].height, d.shapes[0].bevel) = (height, height.abs());
        o.state.paint.decals = vec![d];
        o
    }

    #[test]
    fn cavities_darken_the_occlusion() {
        let mut o = engraved(-0.1);
        let (f, out) = (top(&o), Vec3::new(0.6, 1.0, 0.0));
        let open = |o: &Object, p| {
            let m = baked_maps(o);
            assert_eq!(texel(o, &m.color, f, p), GREY, "not in the color");
            m.orm.as_ref().map(|t| texel(o, t, f, p)[0])
        };
        // Half by default.
        assert_eq!(open(&o, TOP), Some(128));
        assert_eq!(open(&o, out), Some(255));
        let slope = open(&o, Vec3::new(0.35, 1.0, 0.0)).unwrap();
        assert!((150..230).contains(&slope), "{slope}");
        o.state.paint.finish.relief.cavity = 1.0;
        o.version += 1;
        assert_eq!(open(&o, TOP), Some(0));
        // What stands out is not a cavity, and neither is a flat surface.
        assert_eq!(open(&engraved(0.1), TOP), None);
        o = engraved(-0.1);
        o.state.paint.finish.relief.cavity = 0.0;
        assert_eq!(open(&o, TOP), None);
        // Color maps have no occlusion.
        o = engraved(-0.1);
        o.state.paint.maps = Maps::Color;
        assert_eq!(open(&o, TOP), None);
    }

    #[test]
    fn cavities_multiply_the_other_shadows() {
        let mut o = pbr(l_shape());
        o.state.paint.finish.ao.strength = 1.0;
        let corner = Vec3::new(-0.05, 0.5, 0.0);
        let f = face_near(&o, Vec3::Y, Vec3::new(-0.5, 0.5, 0.0));
        let open = |o: &Object| texel(o, baked_maps(o).orm.as_ref().unwrap(), f, corner)[0];
        let before = open(&o);
        assert!((20..200).contains(&before), "{before}");
        let mut d = square(&o, 0.4, None, Default::default());
        d.to_decal *= Mat4::from_translation(TOP - corner);
        d.shapes[0].height = -0.01;
        o.state.paint.decals = vec![d];
        o.version += 1;
        let after = open(&o);
        assert!(after.abs_diff(before / 2) <= 1, "{before} {after}");
    }

    #[test]
    fn heights_are_shown_in_world_meters() {
        let mut o = engraved(-0.1);
        let raised = {
            let mut s = square(&o, 0.1, None, Default::default());
            (s.shapes[0].height, s.shapes[0].bevel) = (0.05, 0.05);
            s
        };
        o.state.paint.decals.push(raised);
        let (f, out) = (top(&o), Vec3::new(0.6, 1.0, 0.0));
        let (t, max) = height_texture(&o);
        assert!((max - 0.1).abs() < 1e-6, "{max}");
        assert_eq!(texel(&o, &t, f, out), [128, 128, 128, 255]);
        assert_eq!(texel(&o, &t, f, Vec3::new(0.25, 1.0, 0.0))[0], 1);
        assert_eq!(texel(&o, &t, f, TOP)[0], 65, "half as deep");
        assert_eq!(t.rgba[0], [128, 128, 128, 255]);
        assert_eq!(*channel_texture(&o, Channel::Height), t);
        assert_eq!(bake_channel(&o, 256, 4, Channel::Height).0, t);

        // The node is scaled: so is its relief.
        let root = o.root();
        o.node_mut(root)
            .set_from_matrix(Mat4::from_scale(Vec3::splat(3.0)));
        let (scaled, max) = height_texture(&o);
        assert!((max - 0.3).abs() < 1e-6, "{max}");
        assert_eq!(scaled, t);

        // Nothing to show.
        o.state.paint.decals.clear();
        let (t, max) = height_texture(&o);
        assert_eq!(max, 0.0);
        assert!(t.rgba.iter().all(|p| *p == [128, 128, 128, 255]));
    }

    #[test]
    fn wear_goes_over_a_decal_material() {
        let mut o = pbr(cube());
        hard_edges(&mut o, 0.1);
        o.state.paint.finish.edges.wear = 1.0;
        // Over the whole face, edges included.
        o.state.paint.decals = vec![square(&o, 1.0, None, glow([0, 255, 0], 1.0))];
        let (f, edge) = (top(&o), Vec3::new(0.0, 1.0, 0.97));
        let m = baked_maps(&o);
        let light = m.emissive.as_ref().unwrap();
        assert_eq!(texel(&o, light, f, TOP), [0, 255, 0, 255]);
        assert_eq!(texel(&o, light, f, edge), [0, 0, 0, 255]);
        let orm = m.orm.as_ref().unwrap();
        assert_eq!(texel(&o, orm, f, edge), [255, 89, 255, 255]);

        // Half worn: halfway from what is under it, decal included.
        o.state.paint.finish.edges.wear = 0.5;
        o.version += 1;
        let m = baked_maps(&o);
        let orm = m.orm.as_ref().unwrap();
        assert_eq!(texel(&o, orm, f, edge), [255, 172, 128, 255]);
        let light = m.emissive.as_ref().unwrap();
        assert_eq!(texel(&o, light, f, edge), [0, 188, 0, 255]);
        let tint = o.state.paint.finish.edges.wear_tint;
        let half = color::mix(Rgba(GREY), tint, 0.5);
        assert_eq!(texel(&o, &m.color, f, edge), half.0);
    }

    #[test]
    fn palette_maps_follow_entries() {
        let mut o = pbr(cube());
        let f = top(&o);
        let p = &mut o.state.paint;
        (p.mode, p.ops) = (PaintMode::Palette, Vec::new());
        p.palette = vec![Rgba(GREY), Rgba([1, 2, 3, 255])];
        p.palette_surface.insert(0, metal(1.0));
        p.palette_surface.insert(1, glow([255, 0, 0], 2.0));
        let cell = |t: &Texture, slot| t.sample_nearest(PaintData::palette_uv(slot));

        // Every face uses entry 0: factors are enough, and entry 1 does not count.
        let m = baked_maps(&o);
        assert_eq!((m.orm.clone(), m.metallic, m.roughness), (None, 1.0, 1.0));
        assert_eq!(m.emissive, None);

        edit_face(&mut o, f, |x| x.paint = None);
        let m = baked_maps(&o);
        assert_eq!(*m.color, o.state.paint.palette_texture());
        let orm = m.orm.as_ref().unwrap();
        assert_eq!((orm.width, orm.height), (m.color.width, m.color.height));
        assert_eq!(cell(orm, Some(0)), [255, 255, 255, 255]);
        assert_eq!(cell(orm, Some(1)), MATTE);
        assert_eq!(cell(orm, None), MATTE);
        assert_eq!((m.metallic, m.occlusion), (1.0, false));

        edit_face(&mut o, f, |x| x.paint = Some(1));
        let m = baked_maps(&o);
        assert_eq!(m.emissive_strength, 2.0);
        let glow = m.emissive.as_ref().unwrap();
        assert_eq!(cell(glow, Some(1)), [255, 0, 0, 255]);
        assert_eq!(cell(glow, Some(0)), [0, 0, 0, 255]);

        o.state.paint.maps = Maps::Color;
        let m = baked_maps(&o);
        assert!(m.orm.is_none() && m.emissive.is_none());
        assert_eq!((m.metallic, m.roughness), (0.0, 1.0));
    }

    #[test]
    fn color_maps_hold_the_painted_texture_only() {
        let mut o = l_shape();
        hard_edges(&mut o, 0.1);
        let f = &mut o.state.paint.finish;
        (f.ao.strength, f.edges.crease, f.edges.wear) = (1.0, 0.5, 1.0);
        (f.surface.metallic, f.surface.emissive) = (1.0, Rgba([255, 0, 0, 255]));
        let m = baked_maps(&o);
        let p = &o.state.paint;
        assert_eq!(*m.color, bake(&o, p.resolution, p.padding).0);
        assert!(m.normal.is_none() && m.orm.is_none() && m.emissive.is_none());
        assert_eq!((m.metallic, m.roughness, m.occlusion), (0.0, 1.0, false));
        // Without the painted light and shadows the color differs.
        o.state.paint.maps = Maps::Pbr;
        o.version += 1;
        let pbr = baked_maps(&o);
        assert_ne!(pbr.color, m.color);
        let p = &o.state.paint;
        assert_eq!(*pbr.color, bake(&o, p.resolution, p.padding).0);
    }

    #[test]
    fn maps_are_cached_by_version() {
        let mut o = pbr(cube());
        let a = baked_maps(&o);
        assert!(Arc::ptr_eq(&a, &baked_maps(&o)));
        assert!(Arc::ptr_eq(&a.color, &crate::baked(&o)));
        assert!(!Arc::ptr_eq(&a, &baked_maps(&o.scratch())));
        o.version += 1;
        assert!(!Arc::ptr_eq(&a, &baked_maps(&o)));
    }

    #[test]
    fn material_channels_are_grey() {
        let mut o = pbr(cube());
        let side = face_near(&o, Vec3::X, Vec3::X);
        o.state.paint.finish.surface.roughness = 0.3;
        // Uniform: no texture, but the channel still shows the value.
        let t = channel_texture(&o, Channel::Roughness);
        assert_eq!(texel(&o, &t, side, Vec3::X), [77, 77, 77, 255]);
        with_surface(&mut o, side, metal(1.0));
        let t = channel_texture(&o, Channel::Metallic);
        assert_eq!(texel(&o, &t, side, Vec3::X), [255; 4]);
        let f = top(&o);
        assert_eq!(texel(&o, &t, f, TOP), [0, 0, 0, 255]);
        assert_eq!(*t, bake_channel(&o, 256, 4, Channel::Metallic).0);
        let t = channel_texture(&o, Channel::Occlusion);
        assert_eq!(texel(&o, &t, f, TOP), [255; 4]);
        let t = channel_texture(&o, Channel::Emissive);
        assert_eq!(texel(&o, &t, f, TOP), [0, 0, 0, 255]);
        assert_eq!(*channel_texture(&o, Channel::Color), *crate::baked(&o));
    }

    /// Values that no tool accepts, but that a damaged file can hold.
    #[test]
    fn damaged_materials_stay_in_range() {
        let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -3.0, 7.0, 1e30];
        let check = |o: &Object| {
            let m = baked_maps(o);
            let factors = [m.metallic, m.roughness];
            assert!(
                factors.iter().all(|v| (0.0..=1.0).contains(v)),
                "{factors:?}"
            );
            let strength = m.emissive_strength;
            assert!((1.0..=100.0).contains(&strength), "{strength}");
        };
        for v in odd {
            let all = SurfaceOverride {
                metallic: Some(v),
                roughness: Some(v),
                roughness_variation: Some(v),
                emissive: Some(Rgba([255, 255, 255, 255])),
                emissive_strength: Some(v),
            };
            // On all the object, then on one face, in a drawing, and on worn edges.
            let mut o = pbr(cube());
            o.state.paint.resolution = 64;
            let ov = FinishOverride {
                surface: all,
                ..Default::default()
            };
            o.state.paint.finish = o.state.paint.finish.resolve(&ov);
            check(&o);
            let mut o = pbr(cube());
            o.state.paint.resolution = 64;
            let f = top(&o);
            with_surface(&mut o, f, all);
            check(&o);
            let mut o = pbr(cube());
            o.state.paint.resolution = 64;
            let d = square(&o, 0.5, None, all);
            o.state.paint.decals.push(d);
            check(&o);
            let mut o = pbr(cube());
            o.state.paint.resolution = 64;
            hard_edges(&mut o, 0.2);
            let e = &mut o.state.paint.finish.edges;
            (e.wear, e.wear_metallic, e.wear_roughness) = (v, v, v);
            check(&o);
            // And on a color of the palette.
            let mut o = pbr(cube());
            o.state.paint.mode = PaintMode::Palette;
            o.state.paint.palette = vec![Rgba(GREY)];
            o.state.paint.palette_surface.insert(0, all);
            check(&o);
        }
    }

    /// A shape is clipped by an earlier one: a damaged file can say otherwise.
    #[test]
    fn a_clip_shape_that_does_not_come_first_is_ignored() {
        let mut o = pbr(cube());
        o.state.paint.resolution = 64;
        let mut d = square(
            &o,
            0.3,
            Some(DecalFill::Flat(Rgba([9, 9, 9, 255]))),
            metal(1.0),
        );
        d.mirrored = Some(d.to_decal);
        (d.shapes[0].flip, d.shapes[0].height) = (false, 0.05);
        o.state.paint.decals.push(d);
        let maps = |clip: Option<u16>| {
            let mut o = o.clone();
            o.state.paint.decals[0].shapes[0].clip = clip;
            o.version += 1;
            let _ = crate::relief_issues(&o);
            baked_maps(&o)
        };
        let alone = maps(None);
        for clip in [0, 1, u16::MAX] {
            let m = maps(Some(clip));
            assert_eq!(m.color, alone.color);
            assert_eq!((&m.orm, &m.normal), (&alone.orm, &alone.normal));
        }
    }
}
