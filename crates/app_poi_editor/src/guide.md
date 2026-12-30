Build a place for Fusion World: a cabin in the woods, a diner by the road, a house on a town lot. Fusion World sets it down in the
country it generates between the game's worlds. A place is one JSON file and needs no plugin.

## Start

1. Set the place's name and kind in the **Place** panel. The yellow line on the ground is its footprint.
2. Search the **Objects** panel and drag an object into the scene. Double-click adds it in the middle of the view.
3. Save with **File > Save to mod folder**. The file goes to `F4SE/Plugins/FusionWorld/Locations` in that folder. Restart the game to see it.

The green arrow points out of the front, where the road or the street is. The blue figure is as tall as the player.

## Objects

- The game's own objects are read at the start. Pick another plugin in the list to read it too, or add one from another folder with **Add plugin**.
- Every word of the search must match the editor ID, name or model path. `chair|bench` finds either.
- Quest objects, markers, unique people and workshop copies stay hidden unless you tick **Everything**. Most of them do not belong in a place.
- Players without a plugin that the place uses never see the place.

## Moving things

- Drag an object to slide it over the ground and whatever else is under the cursor.
- **W**, **E** and **R** show the handles to move, turn and scale. **Escape** hides them.
- **End** drops the selection onto what is below it.
- **Ctrl+click** adds to the selection. **Ctrl+D** duplicates, **Delete** removes, **Ctrl+Z** and **Ctrl+Y** undo and redo.
- Right drag turns the view, middle drag moves it, the wheel zooms. **F** frames the selection and **Home** the whole place.

## Good to know

- 70 units are about one metre. Angles turn clockwise seen from above.
- New objects go to the end of the list, because saved games know objects by their number. Removing one renumbers all that follow, so
  avoid that in a file that players already have.
- The **Problems** panel shows what the game would refuse in red. The rest is worth a look. Click a line to go to the object.
- Rooms are shown but not edited here. They stay in the file as they are, also when you move the walls around them.
