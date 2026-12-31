# Forgeron MCP

**Describe it. Your AI agent models it. Drop it into your game.**

Got a game idea but no 3D artist? With Forgeron MCP, your AI agent (Claude Code, for example) becomes your modeler. Ask for a treasure chest, a cottage, a cartoon character or a tank: it builds it, paints it, checks its own work and hands you a 3D file ready to import.

> *"Make me a low-poly wooden treasure chest with metal fittings, and export it for my game."*

That's it. No modeling software to learn.

## See what it can make

These models were built and painted with Forgeron MCP. The views are rendered by the engine itself; only the backdrop and soft shadows were added for presentation.

### Crystal bee

![A low-poly armored bee with golden fittings and crystal wings, seen from four angles](docs/images/bee.png)

### Grumpy grandpa in a go-kart

![A cartoon grumpy old man with a big red nose and a "Tel Aviv team" bucket hat, driving a blue number 1 go-kart, seen from four angles](docs/images/kart.png)

## Real materials (PBR)

Ask for metal, varnish, carbon fiber or glowing lights, and Forgeron MCP makes the texture maps that game engines use to light them.

![A green armored helmet with a black visor, brushed metal parts, orange lights and a carbon fiber back, seen from four angles](docs/images/helmet.png)

Rivets, vents, engravings and even the weave of the carbon fiber are painted, not modeled. They become a **normal map**, which makes light react as if the relief were there, without adding a single polygon:

![The back of the helmet in four steps: the smooth gray mesh, its normal map, the gray mesh with the normal map showing vents, rivets and carbon weave, and the finished helmet](docs/images/helmet-normal-map.png)

The exported `.glb` carries everything: color, normal, metallic, roughness, occlusion and emissive maps. This helmet has about 25,000 triangles. It is shown here with the photo studio lighting of the live preview.

> *"Model a sci-fi helmet from this picture, with PBR materials: painted metal, a glossy black visor and a carbon fiber back."*

## Why try it

- **Free.** Forgeron MCP is open source (MIT license). No subscription, no credits, no limit on the number of models. *(Your AI agent has its own pricing.)*
- **100% local.** The 3D engine runs on your computer. Your models stay with you: no Forgeron MCP account, nothing uploaded to a Forgeron MCP server. *(Your AI agent still talks to its own service.)*
- **Lightweight.** One small program, no graphics card needed.
- **Watch it happen.** A page in your browser shows the model being built in front of you. Orbit around it, zoom in, adjust the lighting.
- **Faithful to your pictures.** Give it a reference image: the agent compares its model against it and fixes the differences.
- **Game-ready.** Exports to `.glb`, supported by Godot, Unreal, Unity (with the glTFast package) and Blender.
- **You stay in control.** Undo, redo, save a checkpoint and come back to it: a failed experiment never costs you your work.

## Install

You need an AI agent that supports MCP, such as [Claude Code](https://claude.com/claude-code).

**Mac or Linux**, in a terminal:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/jsellam/forgeron-mcp/releases/latest/download/forgeron-mcp-installer.sh | sh
```

**Windows**, in PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/jsellam/forgeron-mcp/releases/latest/download/forgeron-mcp-installer.ps1 | iex"
```

Close your terminal, open a new one, and check that everything works:

```sh
forgeron-mcp --version
```

## Turn on the MCP

MCP is the "plug" that lets your agent use Forgeron MCP. It takes one command.

First, create a folder for your creations:

```sh
mkdir my-game
cd my-game
```

### Claude Code

From that folder (Mac, Linux or Windows PowerShell):

```sh
claude mcp add forgeron-mcp -- forgeron-mcp mcp --project "$PWD"
```

Then start `claude` in the same folder and type `/mcp`: `forgeron-mcp` should show as connected.

### Claude Desktop, Cursor, Windsurf

Add this to the app's MCP configuration file, replacing the path with your folder:

```json
{
  "mcpServers": {
    "forgeron-mcp": {
      "command": "forgeron-mcp",
      "args": ["mcp", "--project", "/path/to/my-game"]
    }
  }
}
```

Restart the app. You're ready.

## Your first model

Ask your agent:

> *"With Forgeron MCP, open the live preview, then model a low-poly wooden crate, paint it and export it as crate.glb."*

`crate.glb` lands in your `my-game` folder. Drag it into your game engine.

A few ideas for what's next:

- *"Make a beat-up version with broken planks."*
- *"Here's a drawing of my hero, recreate it."*
- *"Build a village kit: house, well, fence and barrel, all in the same style."*

**Tip:** the more precise you are (style, proportions, colors, reference image), the better the result.

## The modeling toolbox

You don't need to know these: your agent picks them for you.

| Tool | What it does |
|---|---|
| Primitives | Boxes, planes, cylinders, cones, spheres, tori, tubes |
| Outline extrusion | Gives volume to a drawn silhouette |
| Lathe | Vases, barrels and columns from a profile |
| Sweep | Cables, rails and handles along a path |
| Extrude | Grows new parts out of a face, including arms, horns or branches in several steps |
| Inset | Doors, windows, panels |
| Bevel | Softens edges |
| Loop cut and subdivide | Adds detail where it's needed |
| Bridge | Connects two openings |
| Move, rotate, scale | Shapes the model point by point |
| Mirror and array | Symmetrical models, bars, steps, wheels |
| Smoothing and sharp edges | Soft or faceted look |
| Parts and hierarchy | Assembles separate parts, places details on a surface |
| Pivot points | Doors that open, wheels that spin, limbs ready to animate |
| Quality checks | Finds mesh defects and surfaces that would flicker in-game |

## The texturing toolbox

| Tool | What it does |
|---|---|
| Face colors | The crisp low-poly look, with a palette |
| Gradients | Smooth transitions from one color to another |
| Grain and noise | Gives surfaces some substance |
| Organic color ramps | Rocks, dirt, moss, veined wood |
| Patterns | Bricks, tiles, planks, stones |
| Ready-made materials | Wood planks, stone bricks, rough stone, roof tiles, painted metal, fabric |
| Hand-painted finishes | Lit edges, shaded creases, contact shadows, subtle color shifts |
| Decals | Eyes, mouths, logos, numbers, dials, stripes, stains |
| Real materials (PBR) | Metal, varnish, glow and relief such as rivets and engravings, exported as glTF texture maps |
| Automatic UV unwrapping | Prepares surfaces for textures, with no effort from you |

![A wooden crate with riveted metal corners and a brass plate engraved with two arrows, seen in the live preview](docs/images/showcase-pbr.png)

## Good to know

- Forgeron MCP is made for **low-poly** and stylized art, not photorealism.
- The live preview needs an internet connection to load its 3D viewer. The modeling itself happens on your machine.

## Learn more

- [Technical documentation](docs/TECHNICAL.md): command line, options, how it works
- [Full tool reference](docs/TOOLS.md)
- [Modeling guide](docs/MODELING.md)

## License

Free and open source under the [MIT license](LICENSE).
