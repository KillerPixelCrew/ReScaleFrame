# Late frame warp (Direct3D 12)

Right before a picture is presented it is moved to the newest view the engine knows of, so that
input sampled after the frame was simulated is still seen. The contract is
`runtime/orchestrator/include/rescaleframe/frame_warp_d3d12.h`, the owner
`runtime/orchestrator/src/frame_warp12.rs`.

The engine calls `rsf_frame_warp12_record` once for every presented frame, when the scene is
complete and no interface is over it, and reports its camera and the way from it to the newest
view. A translation is optional: an engine gives one only where it can vouch for it, such as a
camera on a boom whose pivot is known.

## How the picture is moved

- **Rotation only:** a homography per frame. Depth is not needed for the picture. 1 pass.
- **With a translation, or with objects that move with the camera:** the depth is scattered into
  the new view with the closest surface winning, each pixel then knows its depth there and reads
  its place in the old picture through it. Gathering keeps the filtering. 4 passes.
- **Objects in the player's hands** (`attached_distance`) stay where they are on the screen.
- **The edges:** what was outside of the picture is known to nobody. The band beside an uncovered
  edge, three times as wide as what is uncovered, is stretched by a parabola that starts with
  slope one. Nothing is repeated, and the stretch is twofold at the very edge.
- **Holes behind things:** filled with the surface behind, mirrored about where it comes into sight.
  The frame before is no help here: under a steady turn the same side is uncovered in every frame.
- A view that moves the picture by less than 1/32 pixel leaves it alone, every bit.

Sources: McMillan and Bishop, "Plenoptic Modeling" (SIGGRAPH 1995), for the warping equation;
Mark, McMillan and Bishop, "Post-Rendering 3D Warping" (I3D 1997), for warping by depth and its
holes; van Waveren, "The Asynchronous Time Warp for Virtual Reality on Consumer Hardware" (VRST
2016), for the rotational warp and what it leaves at the edges; Catmull and Rom, "A Class of Local
Interpolating Splines" (1974), for the filter. No other implementation's code was read.

## Frame generation

Generators are told of a warped frame as if it had been rendered from the newest view: picture,
depth, motion and camera all belong to it. The motion leads to where the last frame *showed* a
point, so it contains the last frame's own warp.

Checked in the vendors' documentation on 2026-12-20:

| Vendor | What it says | What follows |
|---|---|---|
| DLSS-G, Streamline 2.14.16, section 5.1 | Depth has to be the one the motion was made with; the HUD-less colour has the same effects as the back buffer. The bidirectional distortion field is optional, for a distorted picture whose depth and motion are *un*distorted | Nothing is tagged: depth and motion are moved along |
| FSR frame generation, `frame-interpolation-api.md`, "Distortion Field" | The same: for colour that no longer aligns with motion and depth | Nothing is registered |
| XeSS-FG developer guide | No such input. Motion in pixels to the previous frame, HUD-less colour like the back buffer, the view matrix | Nothing more is needed |

Generated pictures lie between two warped ones and are not warped once more. DLSS-G and XeSS-FG
present them themselves and offer no place for it; FSR's present callback would, for one vendor of
three.

A frame that was not warped after one that was has motion to a place the last frame did not show:
generation is reset for that frame.

## NVIDIA Reflex 2 Frame Warp

`RSF_FRAME_WARP_NVIDIA` has a name and no implementation. On 2026-12-20 the public Streamline
2.14.16 has the feature's number, the type of a mask and Reflex's camera data, and no header,
options or guide for the feature; the public NGX SDK has nothing of it; NVIDIA's developer page
offers a notice for when it can be integrated. `rsf_frame_warp12_backend` says
`INTERFACE_NOT_PUBLIC` where the library lies in the folder named. Nothing is guessed.

## Validation

Unit tests of the maps, the band and the camera handed on. The passes run on Windows' software
adapter in `frame_warp12/passes_tests.rs`: depth and motion of a warped frame against the same
scene seen from the newest view. Not game-tested. The option belongs to the engine's side, as the
frame description says for each frame whether and how far; no adapter here offers it yet, and one
that does adds its overlay control.
