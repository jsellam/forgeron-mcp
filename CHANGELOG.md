# Changelog

## v0.2.0

Real materials: models can now be metal, varnished, glowing, engraved or riveted, and export with the texture maps that game engines expect.

### New

- **PBR materials.** Metal, roughness, varnish, glow and worn edges, as an option for each object. The `.glb` carries the color, normal, metallic-roughness, occlusion and emissive maps. Objects keep the hand-painted look unless you ask for PBR.
- **Painted relief.** Rivets, engravings, joints and grain become a normal map, with soft or sharp bevels and rounded edges, without adding polygons.
- **Images as decals.** Project a black and white picture or a height map onto a surface, as color, relief or both.
- **Symmetric drawings.** One drawing can cover both sides of a model, and `mirror` keeps the drawings.
- **Lighter web files.** Exported textures are optimized PNG: same pixels, smaller files.
- **Live preview.** It shows PBR objects and each of their maps, and has a new photo studio lighting for metal and glass.
- **Better guidance for the agent.** It settles the polygon budget and the kind of paint before it starts, knows more about texturing, and is warned when relief or a shape would not show.

### Fixed

- Windows: a command no longer waits for the background process it starts, which could block it for up to 30 minutes.
- Windows: saving or exporting no longer fails when another program, such as an antivirus, has the file open for an instant.
- A slow computer has one minute to start the background process instead of 10 seconds.
- Damaged scene files are refused without doing harm.

### Before you upgrade

Scenes from v0.1.0 open in v0.2.0. The other way round does not work: v0.1.0 cannot open a scene saved by v0.2.0.

## v0.1.0

First release.
