# Vehicle Maker

Makes a drivable B21_Vehicles vehicle from a model: a Fallout 4 NIF or an FBX.

1. **File > Open model.** For an FBX drawn Y-up, tick *Drawn Y-up*, and give each shape a material (.bgsm) under *Vehicle*.
   An FBX opens at its own unit (70 game units a metre), and a mesh of several materials opens as a shape each,
   `<mesh>_<material>`.
2. **Orient.** Turn the nose to +Y and *Drop to ground* so the tyres stand on the grid.
3. **Parts.** Check **Vehicle type** at the top of the **Part** window. Choose *Tank* for tracks and skid
   steering or *Car* for a wheeled car, even one with a turret. This sets the same preset as **Catalog**.
   Click a loose piece with *Select piece* or use *Paint* or *Lasso* on the model. Choose a **Part type**
   for that selection. Choose *General* for a separate part without special movement.
   - **Wheel** fits a cylinder to the selected triangles. Check the centre, radius and width under *Fit wheel*.
     Drag the handles or type the values. *Refit to selection* measures the original painted faces again.
     If the tyre is attached to the body, tick *Fused to the body* to cut
     it out. Otherwise the cylinder takes loose pieces inside it. Choose *General* to restore the original
     selection. For separate tyres, *Quick wheel* (5) selects and fits each wheel in one click.
   - **Steering wheel** fits the rider's hands to the rim. Select the rim and hub together.
   - **Turret** and **Gun** work on any preset. For a car with a roof turret, keep *Car*. Select the rotating
     base and choose *Turret*. Then select the barrel as a separate part and choose *Gun*.
   - Hover over *Vehicle type* to see which vehicles support rotors, track links and other special parts.
   - **Parts list** in the Vehicle window shows each part's colour, name and type. Click a row or click a marked
     piece with *Select piece* to edit it. Hover over a row for its triangle count and cut method.
   - **Move pivot** shows arrows at the selected part's rotation point. Drag an arrow in the viewport or edit
     *Position* in the Part window. The mesh stays in place. *Done* or Esc keeps the change. *Reset to fit*
     restores the automatic pivot. Wheels use their centre controls and track links follow the track.
   - *Select piece* starts a new part when you click an unmarked piece. Shift+click to add or remove a piece.
   - *Paint* adds triangles as you drag. *Lasso* picks the triangles inside a loop or a *Rectangle*. Tick
     *Through* to include hidden triangles. Hold Shift to erase. Click *New part* before painting another part.
   - *Slice*: cuts the model along a plane where you click (across an axis, or along the clicked face with
     *Face normal*); the part takes the side behind it. Drag the plane's handle to move it, *Flip* it in the Part
     panel. Limit the cut with boxes.
   - *Delete*: removes a piece from the model (and any piece inside its box); Shift+click brings it back.
   - *+ Box* and *+ Ball* make parts cut by a box or a ball: drag their handles or type their sizes.
   - *Mirror across X* (Part panel) adds the matching triangles on the other side. A slice or turn can move painted
     triangles off the model; the Part panel counts them and re-picks the nearest.
   Each part shows in its own colour, the rest stays on the body. Red is deleted.
4. **Seats and lamps.** *Seat*: click the top of the driver's cushion. *Passenger*: click each other seat's
   cushion. *Headlamp*: click each lamp's glass. Under *Collision shapes*, tick the shapes the collision is fitted to
   (none ticked: all of them).
5. **Vehicle.** Name, ID (names the files) and plugin. The **Catalog** window holds the whole B21_Vehicles entry:
   the preset it starts from (car, motorcycle, truck, boat, plane, helicopter or tank), physics, wheels, rider, seats, sounds, lamps, paints and
   more; hover a field for what it does, *x* removes a key (B21_Vehicles takes its default). *Advanced (raw JSON)*
   edits anything the form does not cover. *Save* / *Save as* write the entry into a catalog file, keeping its others.
6. **Export** into a mod folder: `Meshes/VehicleMaker/<ID>.nif`, `F4SE/Plugins/B21_Vehicles/<ID>.json`, the plugin
   and, with mod points placed, `F4SE/Plugins/B21_Vehicles/Mods/<ID>/Mounts.json`. *Export to FBX* writes the model
   with its part nodes and mod points as bones, for modeling your own parts round them in Blender: a point's bone sits
   at its part's origin, turned by its yaw and sized by its scale.
   Enable the plugin with B21_Vehicles installed and spawn it from the console: `help <ID> 4`, then `player.placeatme <form id>`.

The view list (over the viewport, at the left of its second bar) draws the model textured, as wireframe, normals, UV checker or unlit, with the parts
tinted over it, or the parts alone in flat colours. The green arrow on the grid points to the front (+Y).
*Wire* draws the edges over it, *Isolate* shows the selected part alone, *Labels* names the mod points, seats and
lamps over their markers (untick it on a crowded vehicle), *Shapes* hides shapes (hidden ones cannot be
clicked). *Guess physics from the model* (under *Vehicle*) fills the catalog entry's mass, wheel size, suspension length and chassis inertia from the
model's size and its marked wheels (a boat: its draft, half beam and half length instead of the wheels; a plane or
helicopter weighs far less for its size).

**Boats.** Pick the *Boat* preset and mark no wheels: export adds the four hidden wheels B21_Vehicles drives a
boat's Havok vehicle on. Select the blades and hub together or draw a *+ Ball* around them, then choose *Screw*.
The first is `B21Veh_Propeller`, then `B21Veh_PropellerL` and `B21Veh_PropellerR`;
rename them like any part. Each spins about its node at the middle of what it takes (the hub), and its shaft is fitted
to its shape, pointing ahead: *Flip shaft* turns it round. Export writes the screws into the entry's
`boat.propeller_spin` (nodes, the first screw's axis, the preset's rpm) and pushes from the middle screw's hub
(`boat.propeller`). A jet with no screw needs none: set *Boat: propeller* in the Catalog window.

**Planes.** Pick the *Plane* preset and mark at least two landing gear wheels as *Wheel*, including the nose or
tail wheel and the mains. Choose *Propeller* for each propeller. Each spins about its fitted shaft from its hub.
Export writes them all into `plane.propeller` about the first one's axis. Select a control surface and choose
*Flap*, *Aileron*, *Elevator* or *Rudder*. Its hinge is fitted along its front edge, pointing right (or up, for a rudder), and its
node goes on that hinge; *Flip hinge* turns it the other way. Mark the left and right surfaces as two parts: each gets
the mirrored axis. Export writes each into its group (`plane.flaps`, `ailerons`, `elevators`, `rudders`) with the turn
B21_Vehicles reads: flaps 30 down, ailerons 18 (the left one down at full right), elevators 20 up, rudders 22. Change
a turn in the Catalog window's *Plane* section; export keeps it for that node. The flight numbers and each group's
seconds are there too. Not made here: retracting gear (`plane.gear`), jet flames, docks and trim against a
nose-up parked model (set *Plane: trim* by hand).

**Helicopters.** Pick the *Helicopter* preset. Choose *Rotor* for the main rotor, then the tail rotor,
then any fan. Each is written into `rotor.rotors.nodes` with its own axis: a main rotor's points up, a tail rotor's to
the right. *Flip shaft* turns one round: a coaxial pair (as on the Ka-26) has one flipped. Choose *Wheel* for
the wheels and each end of each skid. Mark none and export stands it on four hidden wheels
at its corners, a wheel's radius over its bottom; those reach out as far as the rotor disc, so marked skids sit
better. The flight numbers and the rotors' rpm are in the Catalog window's *Helicopter* section. Not made here:
retracting gear, tilting nacelles, folding blades, docks and the Vertibird's bones.

**Turrets.** The base (`B21Veh_TurretAim`) turns around its bottom ring. On a car, marking only the base
gives you a rotating, unarmed turret. Mark the barrel and mantlet together as *Gun* to add a firing weapon.
The barrel (`C_Head`) pitches around its rear end under the turret, with `B21Veh_Muzzle` at its tip.
Select the base or barrel and choose *Move pivot* to adjust it. The gun uses your catalog weapon or defaults to the tank cannon.
Change it under *Catalog > Turret*. The vehicle keeps its own steering, wheels and physics.

**Tanks.** Pick the *Tank* preset (it skid-steers and turns on the spot). Mark every road wheel, sprocket, idler
and return roller as *Wheel* on both sides. The ones whose bottoms are level with the lowest are road wheels:
each gets a hidden physics wheel at its hub (`Track` + its name) reaching down to the tread's bottom, the front half
on axle 0 and the rear half holding the handbrake (at most 8 a side). Every marked wheel turns with its track
(`tracks`), a road wheel riding up and down with its physics wheel. For each track, select one shoe on the ground
and choose *Track link*. Check the fitted box or draw one with *+ Box*. Its height sets the tread thickness and
its length sets the link spacing. For a solid belt add a second box around one plate, pin to pin. The plate
joins the link and the belt goes. Export lays copies of the link round the wheels on its side (`chains`):
round the wheel ahead of the road wheels, the road wheels front to rear, the wheel behind them, and straight back
over the top; the Part panel shows how many links go round. A shoe tread stays on the body as well: *Delete* it.
For the cannon, follow *Turrets* above. The Tank preset already includes the weapon, ammo and shell.
Each pulley moves with one road wheel. The top run goes straight across without return rollers.
The editor supports a single barrel per turret. It does not create hull guns (`weapons`), other weapons
and projectiles, paints (a turret vehicle's are material swaps) or a wreck model.

**Mod points.** B21_Vehicles' shared mods (machine guns, roof miniguns and rockets, flamethrowers, saw blades, jump
jets, boosters, and a motorcycle's gun, saddlebags and mini boosters) go on any vehicle that has all the points
their parts hang on. In the *Mod points* window, pick a point under its mod, then click the body where the part's
origin goes (the window says where): the part's real model is drawn there, so you see the gun sit on the roof.
*Mirror R and L* puts the partner across X as you place or move one (the left jets turned 180), and a saw arm takes
its blade to its tip. Move the picked point with its gizmo (the arrows move it, the ring turns its yaw, the
scale handles size it) or type its
*At*, *Scale* and *Yaw*; a motorcycle's points are on a
*Node* (the gun on the steering wheel's, bags and mini boosters on `Lean`), *At* then in that node's frame. Each mod
shows how many of its points are placed: green fits, yellow fits only once the rest are placed. The part models come
from the game's data, else from the *B21_Vehicles folder* you give. For a mod of your own, *Your own points* makes
a point by name (as your mod's `parts` give its `point`) and takes the model to draw there (as `parts` give it,
under Meshes, or a file); an R point mirrors to its L once both are made. Points a vehicle's file has that no shared
mod uses show there too. Points are saved with the project and the
catalog (*Save*), and export writes them to `F4SE/Plugins/B21_Vehicles/Mods/<ID>/Mounts.json`; *File > Open vehicle*
loads a vehicle's `Mods/<catalog name>/Mounts.json`. Points are placed by hand: armor and attachments are modeled for
each vehicle and are not made here.

Keys: 1-9 and 0 pick the tools (each tool's button shows its key), Ctrl+Z / Ctrl+Y undo and redo (also on the bar), Del deletes the selected part, F frames it, Home frames all.

**File > Open vehicle** takes a finished vehicle's NIF (already cut) and its catalog (found beside it under
`F4SE/Plugins/B21_Vehicles`, else you pick it; you choose the vehicle when the file holds several). Edit the entry
and *Save*: the NIF is left as it is. Mark new parts and *Export* to cut it again.

Navigate: Ctrl+drag orbits, middle drag pans, the wheel zooms. *File > Save project* writes the cut spec with everything you
marked; *File > Open project* opens it again to carry on. *File > Open plugin* takes an existing plugin to export
into. *Edit* has undo and redo.
