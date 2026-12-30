// C ABI of crates/max_core (Rust staticlib linked into the 3ds Max plugin).
#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct McSkeleton McSkeleton;

// Message of the last failed call on this thread (UTF-8); valid until the next failure.
const char* mc_last_error(void);

// Loads a Havok skeleton.hkx. Returns NULL on failure.
McSkeleton* mc_skeleton_load(const char* utf8_path);
// Data-relative path (e.g. "Meshes/Actors/Character/CharacterAssets/skeleton.hkx"), loose or from
// the Data folder's Meshes/Animations BA2s.
McSkeleton* mc_skeleton_load_game(const char* data_dir, const char* relative_path);
void mc_skeleton_free(McSkeleton* skeleton);
int32_t mc_skeleton_bone_count(const McSkeleton* skeleton);
const char* mc_skeleton_bone_name(const McSkeleton* skeleton, int32_t index);
int32_t mc_skeleton_parent(const McSkeleton* skeleton, int32_t index);
// out[10] = tx,ty,tz, qx,qy,qz,qw, sx,sy,sz (local reference pose). Returns 0 if index is out of range.
int32_t mc_skeleton_reference_pose(const McSkeleton* skeleton, int32_t index, float* out);
// out[12] = world reference pose in Max Matrix3 row order (X, Y, Z axes, translation).
int32_t mc_skeleton_world_tm(const McSkeleton* skeleton, int32_t index, float* out);

typedef struct McClip McClip;

// Samples a Havok animation (.hkx) on `skeleton`: per-frame world transforms with root motion
// applied, plus annotations. NULL on failure.
McClip* mc_clip_load(const McSkeleton* skeleton, const char* utf8_path);
void mc_clip_free(McClip* clip);
int32_t mc_clip_frame_count(const McClip* clip);
float mc_clip_fps(const McClip* clip);
int32_t mc_clip_is_additive(const McClip* clip);
// out[12] = world TM of `bone` (skeleton order) at `frame`. Returns 0 if out of range.
int32_t mc_clip_world_tm(const McClip* clip, int32_t frame, int32_t bone, float* out);
int32_t mc_clip_event_count(const McClip* clip);
// Annotation text (UTF-8); its time in seconds is written to *time.
const char* mc_clip_event(const McClip* clip, int32_t index, float* time);
int32_t mc_clip_warning_count(const McClip* clip);
const char* mc_clip_warning(const McClip* clip, int32_t index);

// Writes an FO4 Havok animation (.hkx). `world` = frames * bone_count Matrix3s (12 floats each, frame-major,
// skeleton order, root motion included); event_times in seconds, event_texts UTF-8. `additive` writes deltas from
// the reference pose with blend hint ADDITIVE. 1 = ok.
int32_t mc_clip_export(const McSkeleton* skeleton, const float* world, int32_t frames, float fps,
                       const float* event_times, const char* const* event_texts, int32_t event_count,
                       int32_t additive, const char* utf8_out_path);

// Retargets a .hkx between FO4 actors ("human", "supermutant", "powerarmor"): skeletons from
// utf8_data_dir (loose or BA2s), result written to utf8_out_path. Returns the track count written,
// 0 on failure.
int32_t mc_clip_retarget(const char* utf8_data_dir, const char* from, const char* to, const char* utf8_clip_path,
                         const char* utf8_out_path);

// Retargeting between any two skeletons. Below, from/to are Data-relative paths or absolute skeleton.hkx
// files; returned strings are freed with mc_string_free and are NULL on failure unless noted.
// Lowercase Data-relative skeletons under meshes/actors, one per line, loose or from the BA2s.
char* mc_actor_skeletons(const char* utf8_data_dir);
// A skeleton (or its skeleton.nif) as a file on disk: absolute as it is, Data-relative loose or extracted into
// %LOCALAPPDATA%\ModBox21\GameFileCache.
char* mc_game_file_on_disk(const char* utf8_data_dir, const char* path);
// The bone map (YAML) for a pair: *origin = 2 saved, 1 built-in, 0 suggested.
char* mc_retarget_map(const char* utf8_data_dir, const char* from, const char* to, int32_t* origin);
// "source\ttarget" lines of a map.
char* mc_retarget_map_pairs(const char* yaml);
// `yaml` with its pairs replaced by those lines; NULL when two sources drive one target.
char* mc_retarget_map_with_pairs(const char* yaml, const char* pairs);
// Stores a pair's map in %LOCALAPPDATA%\ModBox21\RetargetMaps. 1 = ok.
int32_t mc_retarget_map_save(const char* from, const char* to, const char* yaml);
// Retargets with `yaml` (empty = the pair's own map). Returns tracks written, 0 on failure; *warnings
// gets a string to free when it succeeds.
int32_t mc_clip_retarget_map(const char* utf8_data_dir, const char* from, const char* to, const char* yaml,
                             const char* utf8_clip_path, const char* utf8_out_path, char** warnings);
// Converts a first-person human clip onto a third-person clip's stance (the gun follows the first-person
// clip, the body stays in the base clip's first frame). Returns frames written, 0 on failure; *warnings
// gets a string to free when it succeeds.
int32_t mc_clip_to_third_person(const char* utf8_data_dir, const char* utf8_clip_path, const char* utf8_base_path,
                                const char* utf8_out_path, char** warnings);
// Ranks newline-separated candidate skeletons for a clip: first line "1"/"0" = confident, then
// "skeleton\tscore" best first. Seconds on the first call (reads every skeleton from the BA2s).
char* mc_clip_detect_source(const char* utf8_data_dir, const char* utf8_clip_path, const char* candidates);
// Identifies a skeleton's exact bones and proportions.
char* mc_skeleton_fingerprint(const McSkeleton* skeleton);

// Behavior event names (timing vocabulary) for an actor folder, Data-relative
// ("Meshes/Actors/Character", loose + BA2s) or absolute (loose only). One per line; free with
// mc_string_free. NULL on failure. Can take seconds: call off the UI thread.
char* mc_behavior_event_names(const char* utf8_data_dir, const char* utf8_actor_dir);

typedef struct McPreview McPreview;

// NIF geometry (e.g. a weapon) anchored to skeleton bones: each mesh follows its nearest ancestor
// node named like a bone (WEAPON -> Weapon). `path` is a file or Data-relative (loose or BA2).
McPreview* mc_preview_load(const McSkeleton* skeleton, const char* utf8_data_dir, const char* utf8_path);
void mc_preview_free(McPreview* preview);
int32_t mc_preview_mesh_count(const McPreview* preview);
// Mesh name; *bone = skeleton bone index it follows; local[12] = transform relative to that bone.
const char* mc_preview_mesh(const McPreview* preview, int32_t index, int32_t* bone, float* local);
// Flat buffers valid until mc_preview_free: xyz per vertex, uv per vertex (V flipped), 3 indices per triangle.
void mc_preview_mesh_geometry(const McPreview* preview, int32_t index, int32_t* vertex_count, const float** vertices,
                              const float** uvs, int32_t* triangle_count, const uint32_t** triangles);
int32_t mc_preview_warning_count(const McPreview* preview);
const char* mc_preview_warning(const McPreview* preview, int32_t index);

typedef struct McScene McScene;

// FO4 NIF (a file, or a Data-relative path read loose or from the BA2s) -> flat scene (no JSON).
// data_dir resolves materials/textures (loose or BA2).
McScene* mc_scene_load(const char* utf8_data_dir, const char* utf8_path);
// Ragdoll template (ragdoll.rs): "human"/"supermutant"/"dogmeat" or a skeleton NIF path, applied to
// `count` rig nodes (names, 12-float world TMs). Nodes with no parent and no props are the rig's
// bones (by name); the rest are new collision proxies / constraint helpers under them. Free with
// mc_scene_free; null = mc_last_error.
McScene* mc_ragdoll_template(const char* utf8_data_dir, const char* template_name, const char* const* names,
                             const float* worlds, int32_t count);
void mc_scene_free(McScene* scene);
int32_t mc_scene_node_count(const McScene* scene);
// Node name; parent (-1 root), local[12] relative to parent, material (-1 none), hidden, has_mesh,
// props = "key=value" lines (CRLF) for the node's user properties. Parents precede children.
const char* mc_scene_node(const McScene* scene, int32_t index, int32_t* parent, float* local, int32_t* material,
                          int32_t* hidden, int32_t* has_mesh, const char** props);
// Mesh buffers (valid until mc_scene_free): xyz, normals, uv (V flipped), rgba (NULL if none), triangles.
int32_t mc_scene_mesh(const McScene* scene, int32_t index, int32_t* vertex_count, const float** vertices,
                      const float** normals, const float** uvs, const float** colors, int32_t* triangle_count,
                      const uint32_t** triangles);
// Each triangle's segment part (an index into the node's segment_parts prop), or NULL when the
// shape has no segments. Valid until mc_scene_free.
const uint32_t* mc_scene_mesh_parts(const McScene* scene, int32_t index);
// Skin of a node's mesh: returns its bone count (0 = not skinned); out 4 bone slots and 4 weights
// per vertex (unused slots weigh 0), valid until mc_scene_free.
int32_t mc_scene_skin(const McScene* scene, int32_t index, const uint32_t** indices, const float** weights);
// Bone `slot` of a skinned node: returns its node index; bind = the bone's bind transform in the
// shape's space (12 floats, Max rows).
int32_t mc_scene_skin_bone(const McScene* scene, int32_t index, int32_t slot, float* bind);
int32_t mc_scene_material_count(const McScene* scene);
// Material name (.bgsm path); diffuse/normal texture files on disk ("" if missing); flags bit0 alpha
// blend, bit1 alpha test, bit2 two-sided.
const char* mc_scene_material(const McScene* scene, int32_t index, const char** diffuse, const char** normal,
                              int32_t* flags);
int32_t mc_scene_warning_count(const McScene* scene);
const char* mc_scene_warning(const McScene* scene, int32_t index);
// Embedded animation (NiControllerManager sequences), sampled every 1/30 s: frame k sits at
// min(k / 30 s, length).
int32_t mc_scene_sequence_count(const McScene* scene);
const char* mc_scene_sequence(const McScene* scene, int32_t index, int32_t* looping, float* length, int32_t* frames,
                              int32_t* text_keys, int32_t* tracks);
// Text key ("start", "Sound: X", "end", ...); *time = seconds from the sequence start.
const char* mc_scene_sequence_text_key(const McScene* scene, int32_t index, int32_t key, float* time);
// Returns the animated node; *locals = frames * 12 floats (transform relative to the parent).
int32_t mc_scene_sequence_track(const McScene* scene, int32_t index, int32_t track, const float** locals);

// NIF export: add nodes (first = root, parent -1), meshes and materials, then write.
typedef struct McExport McExport;
McExport* mc_export_begin(void);
void mc_export_free(McExport* exp);
// local: 12 floats (Max rows) relative to the parent; props: "key=value" lines. Returns the index.
int32_t mc_export_node(McExport* exp, const char* name, int32_t parent, const float* local, int32_t hidden, const char* props);
// Sets or replaces one prop of an exported node (e.g. visibility_keys read back from the visibility track).
void mc_export_node_prop(McExport* exp, int32_t node, const char* key, const char* value);
// After mc_export_mesh on a cloth particle mesh: the Max vertex of each exported vertex.
void mc_export_cloth_vertices(McExport* exp, int32_t node, const int32_t* sources);
// New cloth on the export's skinned mesh `shape`: `key=value` of the root's BSClothExtraData prop
// (free with mc_string_free); NULL = mc_last_error. `skeleton`: ragdoll template name or NIF, "" = the skin's
// bones only. `fixed`: xyz of the pinned particles in root space, count 0 = automatic.
char* mc_cloth_new(const McExport* exp, const char* shape, const char* data_dir, const char* skeleton, float total_mass, float max_distance,
                   int32_t bend_links, const float* fixed, int32_t fixed_count);
// A scene of node 0 = the owner + the cloth's particle mesh and collidables (free with mc_scene_free).
McScene* mc_cloth_nodes(const char* owner, const char* key, const char* value);
// Collidable preview mesh: 16 vertices (48 floats), 28 triangles (84 indices).
void mc_cloth_tube(float ax, float ay, float az, float bx, float by, float bz, float ra, float rb, float* vertices, uint32_t* triangles);
// Per-vertex buffers split per corner; uvs in Max convention; colors RGBA or NULL.
void mc_export_mesh(McExport* exp, int32_t node, int32_t vertex_count, const float* vertices, const float* normals,
                    const float* uvs, const float* colors, int32_t triangle_count, const uint32_t* triangles);
// Each triangle's segment part (after mc_export_mesh); used when the node has a segment_parts prop.
void mc_export_mesh_parts(McExport* exp, int32_t node, const uint32_t* parts);
// Skins `node`'s mesh (after mc_export_mesh): bones are node indices, binds 12 floats each (bone bind
// transform in the shape's space), 4 bone slots + 4 weights per vertex (weights are normalized).
void mc_export_skin(McExport* exp, int32_t node, int32_t bone_count, const int32_t* bones, const float* binds,
                    const uint32_t* indices, const float* weights);
// flags: bit0 alpha blend, bit1 alpha test, bit2 two-sided (a readable .bgsm/.bgem name overrides them).
void mc_export_material(McExport* exp, int32_t node, const char* name, const char* diffuse, const char* normal, int32_t flags);
// A sequence from 0 to `length` seconds; returns its index. Text keys are seconds from its start
// ("start" and "end" included); a track is `frames` local transforms (12 floats), one per 1/30 s.
int32_t mc_export_sequence(McExport* exp, const char* name, int32_t looping, float length);
void mc_export_sequence_text_key(McExport* exp, int32_t sequence, float time, const char* text);
void mc_export_sequence_track(McExport* exp, int32_t sequence, int32_t node, int32_t frames, const float* locals);
// 1 on success, 0 with mc_last_error(). data_dir is ';'-joined.
int32_t mc_export_write(McExport* exp, const char* data_dir, const char* path);
// The block tree of a NIF file as indented text (mc_string_free); NULL = mc_last_error.
char* mc_nif_tree(const char* path);
int32_t mc_export_warning_count(const McExport* exp);
const char* mc_export_warning(const McExport* exp, int32_t index);

// .bgsm/.bgem as a flat field list (materials crate field registry). effect: 0 BGSM, 1 BGEM.
typedef struct McMaterial McMaterial;
int32_t mc_material_schema_count(int32_t effect);
// Field `index`: returns its internal name; kind 0 bool, 1 float, 2 int, 3 color3, 4 string,
// 5 texture path, 6 material path; gate_op 0 always, 1 <, 2 <=, 3 >, 4 >=, 5 == gate_version;
// def[3] = default value; label = UI label ("" = kept but not shown).
const char* mc_material_schema_field(int32_t effect, int32_t index, int32_t* kind, int32_t* gate_op, int32_t* gate_version,
                                     double* def, const char** label);
// 1 when the field is shown for `version` (has a label and passes its gate).
int32_t mc_material_field_visible(int32_t effect, int32_t index, int32_t version);
// path: absolute file, or a NIF shader name / Data-relative path resolved loose then BA2 through
// data_dir (';'-joined). NULL with mc_last_error().
McMaterial* mc_material_load(const char* utf8_data_dir, const char* utf8_path);
McMaterial* mc_material_new(int32_t effect, int32_t version);
void mc_material_free(McMaterial* material);
int32_t mc_material_is_effect(const McMaterial* material);
int32_t mc_material_version(const McMaterial* material);
// values[3] (bool 0/1, numbers, rgb) and text (strings, trailing NUL dropped; free with
// mc_string_free). NULL when the material's version has no such field.
char* mc_material_get(const McMaterial* material, int32_t index, double* values);
void mc_material_set(McMaterial* material, int32_t index, const double* values, const char* utf8_text);
// Writes at `version` (2, 22 or the version the file had). 1 = ok.
int32_t mc_material_save(const McMaterial* material, int32_t version, const char* utf8_path);
// BGSM v2 -> v22 through the material upgrade itself: its _r/_l (and envmap-metal _metal_d)
// textures are baked from data_dir's sources (';'-joined, loose then BA2) into out_data_dir (a
// mod's Data folder); *written = the files written, '\n'-joined (free with mc_string_free).
// NULL with mc_last_error() for BGEM or when the upgrade skips the material.
McMaterial* mc_material_convert_v22(const McMaterial* material, const char* utf8_material_path, const char* utf8_data_dir,
                                    const char* utf8_out_data_dir, char** written);
// Fallout4HavokMaterial enum tokens (MaterialWeaponPistol...), NullMaterial and Generic first.
int32_t mc_collision_material_count(void);
// Static string; NULL out of range.
const char* mc_collision_material_name(int32_t index);

// Collision bodies made in Max (body.rs). Fits proxies to a mesh in the owning node's space (game
// units): kind = "box", "sphere", "capsule", "hull", "mesh" (one proxy) or "decompose" (hulls;
// tolerance = fraction of the diagonal, at most max_hulls). NULL on failure (mc_last_error).
typedef struct McBodies McBodies;
McBodies* mc_body_fit(const char* kind, const float* vertices, int32_t vertex_count, const uint32_t* triangles,
                      int32_t triangle_count, float tolerance, int32_t max_hulls, int32_t hull_vertices, int32_t reduce_overlaps);
int32_t mc_bodies_count(const McBodies* bodies);
// Proxy `index`: transform in the node (12 floats), mesh arrays (valid until mc_bodies_free) and its
// shape props as key=value lines.
const char* mc_bodies_proxy(const McBodies* bodies, int32_t index, float* local, const float** vertices,
                            int32_t* vertex_count, const uint32_t** triangles, int32_t* triangle_count);
void mc_bodies_free(McBodies* bodies);
// FO4 collision layer names (STATIC, ANIMSTATIC...) by value; static string, NULL out of range.
const char* mc_collision_layer_name(int32_t index);
// A material texture string as a file on disk (loose, or extracted from the Textures BA2s); "" if
// not found. Free with mc_string_free.
char* mc_material_texture_file(const char* utf8_data_dir, const char* utf8_texture);
// Scene material fields (from its .bgsm/.bgem, or mapped from the NIF's inline FO4 shader); NULL
// when none. Valid until mc_scene_free.
const McMaterial* mc_scene_material_fields(const McScene* scene, int32_t index);
// The NIF's inline shader blocks as text ("" when the shape names a material file).
const char* mc_scene_material_inline(const McScene* scene, int32_t index);
// NIF export from a native material: fields are authoritative (no re-read of `name`); a non-empty
// inline_text writes them back as an inline shader instead of naming a material file.
void mc_export_material_fields(McExport* exp, int32_t node, const char* name, const McMaterial* fields,
                               const char* inline_text);

// FO4 water/sky shaders (nif_shaders.rs). `param` is a Max param name (shader_flags1, u_scale,
// water_flags, source_texture, sky_object_type...). get: numbers into *value (returns NULL), text
// returned (mc_string_free); NULL with *value untouched when absent. set: the text with the param
// set (`text` for string params, else NULL and `value`); free with mc_string_free.
char* mc_shader_get(const char* inline_text, const char* param, double* value);
char* mc_shader_set(const char* inline_text, const char* param, double value, const char* text);
char* mc_shader_flag_names(const char* param);
char* mc_human_sub_segments(const char* bones, const int32_t* tri_bone, int32_t tris, int32_t* out);
// Sets node's material to the water/sky shader written from inline_text (shared by name).
void mc_export_shader(McExport* exp, int32_t node, const char* name, const char* inline_text);
// BGS export preset (presets.rs), applied to everything added so far: call right before
// mc_export_write. "" = none. Returns 0 (mc_last_error) for an unknown name.
int32_t mc_export_preset(McExport* exp, const char* preset);
int32_t mc_export_preset_render_order(const char* preset);
// Preset names, '\n'-separated (static string).
const char* mc_export_preset_names(void);
// BGS export settings (export_jobs.rs): kind 0 = scene (name = .max stem), 1 = multi-NIF root,
// 2 = FaceGen node. Returns "path\npreset" (mc_string_free), NULL when the node is not tagged.
char* mc_export_job(int32_t kind, const char* name, const char* node_props, const char* comments, const char* out_dir);
// Animation Bender (bend.rs): node_tms holds nodes * total world TMs (12 floats, frame-major) from
// the start frame on; they are bent in place along the pivot's start->end path (frames frames).
void mc_bend_animation(const float* start, const float* end, int32_t frames, int32_t total, double x, double y, double z,
                       int32_t nodes, float* node_tms);

// Mesh tools (mesh_tools.rs). A sub-segment's Bone ID: Bethesda CRC32 of the lowercased bone name.
uint32_t mc_bone_id(const char* bone_name);
// errors[i] = |value[i] - value[i] stored as a NIF half float|.
void mc_half_errors(const float* values, int32_t count, float* errors);
// Tris to quads: the edges to remove so that pairs of triangles become quads again. points = xyz per vertex,
// triangles = 3 vertex indices each, keep = vertex pairs of edges that must stay. An edge goes only when its two
// triangles are at most flat_angle degrees apart and the quad is not a sliver. Writes vertex pairs to diagonals
// (room for triangle_count / 2 pairs) and returns how many.
int32_t mc_quad_diagonals(const float* points, int32_t point_count, const uint32_t* triangles, int32_t triangle_count,
                          const uint32_t* keep, int32_t keep_count, float flat_angle, uint32_t* diagonals);
// Fix star fans (star_fans.rs): a support ring along the creases inside the sliver patches of a mesh. faces =
// face_count polygons, face_sizes[i] corners each, their vertex indices back to back in face_verts; keep = vertex
// pairs of creased edges (a patch never crosses them; open edges count as creased). Free with mc_star_fix_free.
typedef struct McStarFix McStarFix;
McStarFix* mc_star_fix(const float* points, int32_t point_count, const int32_t* face_sizes, int32_t face_count,
                       const uint32_t* face_verts, const uint32_t* keep, int32_t keep_count, float flat_angle);
// removed = input faces (by position in the input) to delete; points = xyz of new vertices (each on an old edge),
// numbered from point_count on; polygons = polygon_count faces, polygon_sizes[i] corners each, back to back in
// polygon_verts, wound like the faces they replace; source[i] = the removed face polygon i is part of. Valid until
// mc_star_fix_free.
void mc_star_fix_result(const McStarFix* fix, int32_t* removed_count, const uint32_t** removed, int32_t* point_count,
                        const float** points, int32_t* polygon_count, const int32_t** polygon_sizes,
                        const uint32_t** polygon_verts, const uint32_t** source, int32_t* patches);
void mc_star_fix_free(McStarFix* fix);
// N-gon aware loop select (ngon_loops.rs): the edge loops through each seed edge, seeds included, going on round
// n-gons, through poles, triangles and T-junctions on the straightest edge within angle degrees (and no closer
// second), and along open borders. Faces as for mc_star_fix; edges = edge_count vertex pairs as the caller numbers
// edges (a pair naming a vertex past the points is skipped: dead edges); seeds = edge indices. When the loops add
// nothing at angle, they are tried once more at twice it (at most 90). Writes edge indices to out (room for
// edge_count) and returns how many.
int32_t mc_ngon_loops(const float* points, int32_t point_count, const int32_t* face_sizes, int32_t face_count,
                      const uint32_t* face_verts, const uint32_t* edges, int32_t edge_count, const uint32_t* seeds,
                      int32_t seed_count, float angle, uint32_t* out);
// Modkit Tube (tube_pattern.rs): a tube covered in holes, pockets, dimples, bumps or a honeycomb, quads
// only. Lengths in scene units, angles in degrees; out-of-range values are clamped, never refused.
typedef struct McTubeParams {
    float radius, length, thickness;  // thickness 0 = one open surface
    int32_t mode;                     // 0 features, 1 honeycomb
    int32_t shape;                    // 0 circle, 1 slot, 2 rectangle
    int32_t profile;                  // 0 through, 1 pocket (flat floor), 2 dimple (round floor)
    int32_t around, rows;             // rows 0 = as many as fit the length
    float width, feature_length, corner;
    int32_t turn;                     // 1: slot/rectangle length runs around the tube
    float depth;                      // pocket/dimple depth; negative raises the feature
    float stagger;                    // odd rows shift by this fraction of the spacing around
    float twist, start_angle;
    float margin_start, margin_end;
    float support;                    // support loop distance; 0 = low poly
    int32_t sides, loops;
    float ridge;                      // honeycomb ridge width
    int32_t stagger_along;            // 1: stagger shifts odd columns along instead of odd rows around
    int32_t base;                     // 0 tube, 1 plate (plate_width x length x thickness)
    float arc;                        // degrees of tube covered; < 360 = open panel
    float plate_width, margin_side;   // margin_side: border along a plate's or arc's open sides
    int32_t caps;                     // bit 0 start cap, bit 1 end cap (full tubes only)
    float cap_thickness, cap_recess;
    float bore;                       // cap centre hole diameter; 0 closes the cap
    int32_t cap_holes;
    float cap_hole_size, cap_hole_ring;  // hole diameter, radius of the circle they sit on
    float helix;                      // degrees the pattern turns from one end to the other
    int32_t plain;                    // 1 = plain wall: no holes, pockets or honeycomb (caps keep theirs)
    int32_t rings;                    // loops round each feature to its cell edge; 0 = auto (square quads, at least loops)
    int32_t tube_sides;               // segments round a full tube (a multiple of around with features); 0 = auto
} McTubeParams;
typedef struct McTube McTube;
McTube* mc_tube_build(const McTubeParams* params);
// points = xyz per vertex; quads = 4 vertex indices each, counter-clockwise seen from outside; mats = material id
// per quad: 1 outer, 2 inner, 3 wall, 4 floor, 5 end cap. Valid until mc_tube_free.
void mc_tube_result(const McTube* tube, int32_t* point_count, const float** points, int32_t* quad_count,
                    const uint32_t** quads, const uint8_t** mats);
void mc_tube_free(McTube* tube);
// Modkit Rail (rail.rs): an accessory rail along +Y, top up +Z, whose length is a whole number of slot modules
// between two flat stubs; quads only. Styles are rail.rs's table, in real mm (14.2875 mm to the unit); lengths
// here are scene units. Every module, both ends and the mirrored halves share texels (copies sit whole tiles away).
typedef struct McRailParams {
    int32_t style;                    // index into the style table (mc_rail_style)
    int32_t slot_count;               // "slots" is a Qt macro
    float spacing;                    // slot spacing for styles without a pitch of their own
    float stub;                       // flat length at each end (made at least the end size plus support)
    int32_t end_shape;                // 0 square, 1 chamfer, 2 round (top edge of each end)
    float end_size;
    float scale, width_scale, height_scale;
    float support;                    // support loop distance; 0 = low poly
    int32_t mirror_uvs;               // left half on the right half's texels, one tile up (+1 v)
    int32_t bake_copy;                // every other copy +1 u, so a bake sees one
    float uv_offset_u, uv_offset_v, uv_scale;  // uv = offset + layout (scene units) * uv_scale
} McRailParams;
typedef struct McRail McRail;
McRail* mc_rail_build(const McRailParams* params);
// points = xyz per vertex; quads = 4 vertex indices each, counter-clockwise seen from outside; mats per quad:
// 1 top, 2 sides, 3 slot walls and floors, 4 ends; smooth = 1 on a rounded end's faces (one smoothing group), 0
// where every edge is hard; uvs = uv pairs, uv_quads = 4 uv indices per quad. Valid until mc_rail_free.
void mc_rail_result(const McRail* rail, int32_t* point_count, const float** points, int32_t* quad_count,
                    const uint32_t** quads, const uint8_t** mats, const uint8_t** smooth, int32_t* uv_count,
                    const float** uvs, const uint32_t** uv_quads);
void mc_rail_free(McRail* rail);
// Name of style `index`, or NULL past the last; fixed_pitch = 1 when the style has its own slot spacing.
const char* mc_rail_style(int32_t index, int32_t* fixed_pitch);
// Slots that fill `length` between the stubs (what a creation drag sets).
int32_t mc_rail_slots_for_length(const McRailParams* params, float length);
// Modkit Lathe (lathe.rs): a turned part from a profile of (along, radius) points turned around local Z, quads only,
// with quad discs (or a bore) at ends on the axis, support rings beside creases, and bands of shaping around it.
// Band ends are profile point indices (a corner counts once, curve samples not at all). Lengths in scene units.
typedef struct McLathePoint {
    float along, radius;
    int32_t corner;                   // 0 sharp, 1 chamfer (size = distance), 2 round (size = radius), 3 curve sample
                                      // (no band index), 4 smooth vertex (a band index, never a crease)
    float size;
    int32_t segments;                 // round corner segments
} McLathePoint;
typedef struct McLatheCut {
    int32_t kind;                     // 0 none, 1 round (flutes, scallops, star lobes), 2 flats (1-8, a hex = 6), 3 slots
    int32_t count;
    float depth;                      // round/slots: at the band's largest radius (scaled with each ring); flats: in from it
    float width;                      // round/slots: share of each pitch
    float angle;                      // degrees from the front (-Y) to the first cut's centre
    int32_t from, to;
} McLatheCut;
typedef struct McLatheParams {
    int32_t type;                     // preset whose profile is used when no profile is passed
    float radius, height;             // the preset profile scaled to this largest radius and length (<= 0 keeps its own)
    int32_t sides;                    // raised to a multiple of 4 and of every count below, with room in each pitch
    float support;                    // support ring distance beside every crease; 0 = low poly
    float bore;                       // centre hole diameter for open profiles; 0 = solid with quad discs
    McLatheCut cuts[2];
    int32_t grip;                     // 0 none, 1 diamond knurl, 2 serrations (sides / 2 around)
    float grip_depth, grip_margin;
    int32_t grip_from, grip_to;
    int32_t ticks;                    // tick count, 0 = none
    float tick_length, tick_long;     // short and long tick length
    int32_t tick_every;               // every Nth tick is long, 0 = none
    float tick_depth, tick_width;
    int32_t tick_from, tick_to, tick_from_end;
    int32_t pointer;                  // 0 none, 1 line, 2 dot (mid band)
    float pointer_length;             // line length from the band's from end, 0 = the whole band
    float pointer_width, pointer_depth;
    float pointer_angle;              // degrees from the front (-Y)
    int32_t pointer_from, pointer_to;
} McLatheParams;
typedef struct McLathe McLathe;
// profile = NULL (or count < 2) uses the type's profile; closed != 0 makes the profile a ring section.
McLathe* mc_lathe_build(const McLatheParams* params, const McLathePoint* profile, int32_t count, int32_t closed);
// quads counter-clockwise from outside, the first corner on the diagonal to triangulate along (knurl valleys);
// mats per quad: 1 body, 2 grip, 3 markings, 4 cap, 5 bore; smooth = smoothing group bits per quad (0 = faceted).
void mc_lathe_result(const McLathe* lathe, int32_t* point_count, const float** points, int32_t* quad_count,
                     const uint32_t** quads, const uint8_t** mats, const uint32_t** smooth);
// Packed uvs in 0..1: uv_count uv pairs and 4 per quad, aligned with the quads.
void mc_lathe_uvs(const McLathe* lathe, int32_t* uv_count, const float** uvs, const uint32_t** uv_quads);
void mc_lathe_free(McLathe* lathe);
int32_t mc_lathe_preset_count(void);
const char* mc_lathe_preset_name(int32_t index);  // static UTF-8, NULL past the end
// Fills params with the type's defaults (type = index, radius/height = its profile's own); 0 when out of range.
int32_t mc_lathe_preset_params(int32_t index, McLatheParams* params);
// Modkit Knurl modifier (knurl.rs): knurl over a mesh, cells counted per edge ring so faces line up (triangles and
// n-gons are split into quads first). Lengths in scene units, angles in degrees; out-of-range values are clamped.
typedef struct McKnurlParams {
    int32_t shape;                    // 0 diamond, 1 pyramid, 2 dot, 3 cube, 4 triangle, 5 star, 6 grooves, 7 helical, 8 chevron,
                                      // 9 hexagon, 10 brick, 11 basket weave
    int32_t invert;                   // press in (grooves: raise ridges)
    int32_t count_mode;               // 0 fill (cells of about pitch), 1 set (cells per face edge)
    float pitch;
    int32_t cells;
    float size;                       // footprint fraction of the cell; grooves: groove width; brick, basket: land (rest = mortar)
    float height;
    float top;                        // flat top fraction of diamond/pyramid/triangle/star; 0 = point
    float angle;                      // footprint turn in its cell
    int32_t star_points;
    float star_inner;
    int32_t stagger;                  // features on every other cell (checker)
    int32_t direction;                // grooves: 0 along U, 1 along V, 2 both (crossed); helical: 0 right hand, 1 left
    int32_t curve;                    // curve faces through their vertex normals
    int32_t resolution;               // segments per cell side (even)
    float support;                    // support loop distance; 0 = none
    float lattice_angle;              // degrees from U to a cell diagonal (45 = square cells)
    int32_t ridges;                   // basket weave: ridges per cell
} McKnurlParams;
typedef struct McKnurlInput {
    const float* points;
    int32_t point_count;
    const int32_t* face_sizes;
    int32_t face_count;
    const uint32_t* face_verts;
    const float* corner_uvs;          // optional: uv per face corner, aligned with face_verts (the output then has uvs)
} McKnurlInput;
typedef struct McKnurl McKnurl;
McKnurl* mc_knurl_build(const McKnurlParams* params, const McKnurlInput* input);
// Faces counter-clockwise from outside, sizes back to back as in the input; source = input face per output face;
// skipped = input faces with fewer than 3 valid corners. Valid until mc_knurl_free.
void mc_knurl_result(const McKnurl* knurl, int32_t* point_count, const float** points, int32_t* face_count,
                     const int32_t** face_sizes, const uint32_t** face_verts, const uint32_t** source, int32_t* skipped);
// The input uvs carried onto the output: uv_count map points (uv pairs) and one map point per output face corner
// (aligned with face_verts). uv_count = 0 when the input had no uvs.
void mc_knurl_uvs(const McKnurl* knurl, int32_t* uv_count, const float** uvs, const uint32_t** uv_corners);
void mc_knurl_free(McKnurl* knurl);
// Modkit Thread modifier (thread.rs): replaces each tube band of faces (two edge rings with the same vertex count)
// with a screw thread of quads; the rings and every other face stay. Lengths in scene units.
typedef struct McThreadParams {
    int32_t profile;                  // 0 ISO/UTS 60 degree V, 1 trapezoid (30), 2 square, 3 buttress, 4 round
    int32_t raised;                   // 0 cut into the surface (crest on it), 1 raised out of it (root on it)
    float pitch;
    float depth;
    int32_t starts;
    int32_t left_hand;
    float margin_start, margin_end;   // plain surface kept beyond the minimum at each end of the band
    float runout;                     // turns over which the thread fades in and out
    float support;                    // support loop distance; 0 = none
    int32_t resolution;               // round profile: rows per pitch
} McThreadParams;
typedef struct McThreadInput {
    const float* points;
    int32_t point_count;
    const int32_t* face_sizes;
    int32_t face_count;
    const uint32_t* face_verts;
    const float* corner_uvs;          // optional: uv per face corner, aligned with face_verts (the output then has uvs)
    const uint8_t* selected;          // optional, one per face: non-zero = thread it; null or none set = faces across local Z
} McThreadInput;
typedef struct McThread McThread;
// NULL + mc_last_error when the faces are not a tube band or the band is too short for the pitch.
McThread* mc_thread_build(const McThreadParams* params, const McThreadInput* input);
// Output faces back to back (untouched input faces first, in order); source = input face per output face; bands =
// tube bands threaded. Valid until mc_thread_free.
void mc_thread_result(const McThread* thread, int32_t* point_count, const float** points, int32_t* face_count,
                      const int32_t** face_sizes, const uint32_t** face_verts, const uint32_t** source, int32_t* bands);
// Map points (uv pairs) and one per output face corner; uv_count = 0 when the input had no uvs.
void mc_thread_uvs(const McThread* thread, int32_t* uv_count, const float** uvs, const uint32_t** uv_corners);
void mc_thread_free(McThread* thread);
// Modkit Cut modifier (cut.rs): each closed outline, projected along its direction onto the flat area under it,
// becomes a hole, pocket, boss or panel line; only the flat faces around it are rebuilt, all as quads.
typedef struct McCutParams {
    int32_t op;                       // 0 hole (through to the back face), 1 pocket, 2 boss, 3 panel line
    float depth;                      // pocket, boss and panel depth; a hole's depth when nothing is behind it
    int32_t segments;                 // segments around each outline
    int32_t wall_segments;            // rows down each wall
    float panel_width;
    float margin;                     // extra flat surface around the outline rebuilt too
} McCutParams;
typedef struct McCutInput {
    const float* points;
    int32_t point_count;
    const int32_t* face_sizes;
    int32_t face_count;
    const uint32_t* face_verts;
    const float* corner_uvs;          // optional: uv per face corner, aligned with face_verts
    const uint32_t* smoothing;        // optional: smoothing group per face
    int32_t cutter_count;
    const int32_t* cutter_sizes;      // points per outline
    const float* cutter_points;       // xyz per outline point, outlines back to back (the mesh's space)
    const float* cutter_dirs;         // xyz per outline: the direction into the surface
} McCutInput;
typedef struct McCut McCut;
// NULL + mc_last_error when an outline misses the object, runs off its flat area or cannot be joined with quads.
McCut* mc_cut_build(const McCutParams* params, const McCutInput* input);
// source = input face per output face (its material); smoothing per output face. Valid until mc_cut_free.
void mc_cut_result(const McCut* cut, int32_t* point_count, const float** points, int32_t* face_count, const int32_t** face_sizes,
                   const uint32_t** face_verts, const uint32_t** source, const uint32_t** smoothing);
// Map points (uv pairs) and one per output face corner; uv_count = 0 when the input had no uvs.
void mc_cut_uvs(const McCut* cut, int32_t* uv_count, const float** uvs, const uint32_t** uv_corners);
void mc_cut_free(McCut* cut);
// Modkit Hole modifier (hole/mod.rs): round or n-gon holes at the selected vertices (or in the middle of each group of
// selected faces) of any polygon mesh, quads only. Each hole rebuilds the faces round it (the patch); faces outside
// the patches are untouched. Lengths in scene units.
typedef struct McHoleParams {
    int32_t rings;                    // patch size in rings of faces; 0 = the smallest the hole fits in
    float radius;                     // n-gon: distance to its corners
    int32_t sides;                    // points round the hole; 0 = the patch edge's count; rounded to its parity
    int32_t shape;                    // 0 circle, 1 n-gon
    float rotation;                   // degrees
    int32_t conform;                  // 1: surface loops on the surface; 0: on the plane through the vertex
    int32_t border_loops;
    float border_spacing;
    float bevel;                      // rim bevel size; 0 = sharp
    int32_t bevel_segments;
    int32_t mode;                     // 0 cut, 1 blind hole, 2 boss, 3 through hole
    float depth;                      // blind: depth below the vertex; boss: height above it
    int32_t depth_segments;
    float taper;                      // radius at the bottom / top / far side, as a fraction of the radius
    float support;                    // holding loops this far from the wall's ends and inside the cap edge; 0 = none
    int32_t cap;
    int32_t wall_material, cap_material;  // 0-based; -1 = the surface's (the cap then takes the wall's)
    int32_t corners;                  // n-gon corners
    float rounding;                   // n-gon corner rounding, 0 sharp .. 1 round
    float stretch;                    // along the outline's first axis: 0 none, 1 twice as long
    int32_t use_faces;                // 1: `selected` are faces; one hole per connected group, which is its patch
    int32_t average_normal;           // 1: area-weighted normal of the faces; 0: the largest face's
    int32_t outline;                  // 1: border loops are insets of the patch edge, not the hole's shape
} McHoleParams;
typedef struct McHoleInput {
    const float* points;
    int32_t point_count;
    const int32_t* face_sizes;        // 0 = a dead face (face numbers stay the caller's)
    int32_t face_count;
    const uint32_t* face_verts;
    const int32_t* face_material;
    const uint32_t* face_smoothing;
    const float* uvs;                 // optional map channel: uv pairs, and one map point per face corner
    int32_t uv_count;
    const uint32_t* uv_corners;
    const uint32_t* selected;         // the vertices that get a hole (faces when use_faces)
    int32_t selected_count;
} McHoleInput;
typedef struct McHole McHole;
McHole* mc_hole_build(const McHoleParams* params, const McHoleInput* input);
// Delete the `deleted` faces, append the points (numbered after the input's) and the faces (wound like the faces
// they replace). part per face: 0 surface, 1 bevel, 2 wall, 3 cap. Valid until mc_hole_free.
void mc_hole_result(const McHole* hole, int32_t* deleted_count, const uint32_t** deleted, int32_t* point_count,
                    const float** points, int32_t* face_count, const int32_t** face_sizes, const uint32_t** face_verts,
                    const int32_t** face_material, const uint32_t** face_smoothing, const uint8_t** face_part);
// New map points (numbered after the input's) and one map point per new face corner; uv_count = 0 without input uvs.
void mc_hole_uvs(const McHole* hole, int32_t* uv_count, const float** uvs, const uint32_t** uv_corners);
// One line per vertex that got no hole or was adjusted; made = holes made.
const char* mc_hole_notes(const McHole* hole, int32_t* made);
void mc_hole_free(McHole* hole);
// Modkit Outline Extrude modifier (outline_extrude.rs): closed outlines become a slab of quads, thickness up +Z from
// the outline. Outlines inside an odd number of others are holes. Lengths in scene units, draft in degrees;
// out-of-range values are clamped. Edges thinner than the part allows ease off instead of folding.
typedef struct McOutlineParams {
    float thickness;
    float draft;          // degrees the sides lean in toward the top (negative: out)
    int32_t edge;         // 0 sharp, 1 chamfer, 2 round
    float edge_size;      // chamfer width / round radius
    int32_t edge_segments;  // round only
    float support;        // support loop distance beside every crease; 0 = low poly
    int32_t segments;     // segments around the longest outline
} McOutlineParams;
typedef struct McOutline McOutline;
// points = xy pairs of every outline back to back, loop_sizes = loop_count point counts. NULL + mc_last_error when
// nothing can be extruded. Free with mc_outline_free.
McOutline* mc_outline_extrude(const McOutlineParams* params, const float* points, const int32_t* loop_sizes, int32_t loop_count);
// points = xyz; quads = 4 vertex indices each, counter-clockwise seen from outside, a fan from the first corner
// splits each the right way up; mats per quad: 1 top, 2 bottom, 3 side, 4 edge; groups = smoothing groups per quad;
// uvs = uv_count uv pairs in 0..1 and uv_quads their 4 indices per quad. Valid until mc_outline_free.
void mc_outline_result(const McOutline* slab, int32_t* point_count, const float** points, int32_t* quad_count, const uint32_t** quads,
                       const uint8_t** mats, const uint32_t** groups, int32_t* uv_count, const float** uvs, const uint32_t** uv_quads);
void mc_outline_free(McOutline* slab);
// Modkit Even Quads modifier (even_quads.rs): loops through whole strips of quads until a face is about `size` wide.
// corners = the faces' point indices back to back, sizes = their counts. NULL + mc_last_error when there is nothing to
// cut. Free with mc_even_quads_free; the result's arrays are valid until then, source = the input face of each face.
typedef struct McEvenQuads McEvenQuads;
McEvenQuads* mc_even_quads(float size, const float* points, int32_t point_count, const int32_t* sizes, int32_t face_count, const uint32_t* corners);
void mc_even_quads_result(const McEvenQuads* made, int32_t* point_count, const float** points, int32_t* face_count, const int32_t** sizes,
                          const uint32_t** corners, const uint32_t** source);
void mc_even_quads_free(McEvenQuads* made);
// Scene tab (scene_fields.rs): editable rows of a node's user-prop buffer, one per line as
// "id\tgroup\tlabel\tkind\tvalue". root != 0 adds the export-root rows (behavior graph, attach
// techniques, parent attachment, bone LOD, leaf-anim root); triangles = mesh triangle count, -1 for
// none. set returns the buffer with row id set (NULL + mc_last_error on a bad id/value). Free both.
char* mc_scene_fields(const char* props, int32_t root, int64_t triangles);
char* mc_scene_field_set(const char* props, const char* id, const char* value, int64_t triangles);
// New Scene tab setups (see scene_create.rs): kind = lag_bone, lightning, lightning_shape,
// lightning_sequence, particles, light, camera; NULL on error. Free with mc_string_free.
char* mc_scene_create(const char* kind, const char* props, const char* a, const char* b);
// 1 = NiPointLight (out r,g,b,dimmer), 2 = NiCamera (out fov radians,near,far,ortho), 0 = neither.
int32_t mc_object_params(const char* props, float* out);
// "key\tvalue" lines for the props the object's parameters change; mask bit 0 colour/FOV, bit 1 dimmer/clip.
char* mc_object_updates(const char* props, const float* values, int32_t mask);
// Lone NiTransformController tracks: per-frame locals (12 floats each) from time 0 at 30 fps.
int32_t mc_scene_lone_count(const McScene* scene);
int32_t mc_scene_lone_frames(const McScene* scene, int32_t index, int32_t* node);
void mc_scene_lone_copy(const McScene* scene, int32_t index, float* out);
void mc_export_lone_track(McExport* exp, int32_t node, float stop, int32_t frames, const float* locals);

// Modkit Wrap modifier (wrap/mod.rs): tape, cloth, cord, rope, barbed wire or chain wrapped around a cage. Lengths
// in scene units.
typedef struct McWrapParams {
    int32_t pattern;                  // 0 spiral, 1 rings, 2 net
    int32_t profile;                  // 0 strip, 1 round, 2 rope, 3 barbed wire, 4 chain
    float length;                     // spiral: trips along the cage (1 = one end to the other, 2 = there and back)
    float turns;                      // per trip (net: per cord); negative turns the other way
    float width;                      // strip width, or cord/rope/wire/link thickness
    float thickness;                  // strip thickness; also the height of one layer
    int32_t solid;
    int32_t segments;                 // strip quads across
    float divisions;                  // segments per width along the path
    float layers_push, overlap_push;  // lift per trip / per layer underneath, in thicknesses
    int32_t overlap_smooth;
    float tuck_end;                   // percent of the path at its end that goes under
    int32_t tuck_bottom, ease_borders;
    float trim_start;                 // percent cut from the start
    float noise_strength, noise_frequency, noise_distortion, noise_roughness;  // strength in scene units, frequency per turn
    int32_t cage_smoothing;           // subdivision steps of the cage
    float snap_offset, pinch_influence, width_add, width_influence;
    int32_t tear, tear_sparsity, seed;
    int32_t rings;
    float ring_overlap;               // turns past a full ring
    int32_t strands;                  // net: cords each way
    int32_t sides, rope_strands;
    float twist;                      // rope and barbed wire: twists per width
    float barb_spacing, barb_size, link_length;
    float knot_size;                  // net: knot size in cord widths
    int32_t material_id;              // zero-based
} McWrapParams;
// A polygon mesh: face_count faces of face_sizes[i] corners, indices back to back in face_verts; face_uvs = 2 floats
// per corner (the cage's map channel) or NULL.
typedef struct McWrapMesh {
    const float* points;
    int32_t point_count;
    const int32_t* face_sizes;
    int32_t face_count;
    const uint32_t* face_verts;
    const float* face_uvs;
} McWrapMesh;
typedef struct McWrap McWrap;
// cage required (its faces with UV area are followed); snap, pinch and width colliders NULL or in the cage's space.
// NULL + mc_last_error when the cage has nothing to follow. Free with mc_wrap_free.
McWrap* mc_wrap_build(const McWrapParams* params, const McWrapMesh* cage, const McWrapMesh* snap, const McWrapMesh* pinch,
                      const McWrapMesh* width);
// points/uvs per vertex (3 / 2 floats); faces as in McWrapMesh, counter-clockwise from outside; material (zero-based)
// and smoothing group per face. Valid until mc_wrap_free.
void mc_wrap_result(const McWrap* wrap, int32_t* point_count, const float** points, const float** uvs, int32_t* face_count,
                    const int32_t** face_sizes, const uint32_t** face_verts, const int32_t** face_material,
                    const uint32_t** face_smoothing);
void mc_wrap_free(McWrap* wrap);
// Modkit Cable modifier (cable/mod.rs): each spline hangs under gravity between its knots (or follows its curve) and
// is swept into a low poly or a high poly. Lengths in scene units.
typedef struct McCableParams {
    int32_t profile;                  // 0 round, 1 flat, 2 strands, 3 coiled cord, 4 chain, 5 duct
    float width;                      // diameter; flat cable or duct width; chain link width
    float thickness;                  // flat cable thickness; duct height
    int32_t strands;                  // strands: 2..12 (7 and up get a centre strand)
    float twist;                      // strands: turns per width (0 = straight bundle)
    float coil_spacing;               // coiled: gap between coils in wire thicknesses (1 = touching)
    float wire;                       // coiled: wire thickness / width
    float link_length;                // chain: link length in widths
    int32_t droop;                    // 1: hang between the knots; 0: follow the spline
    float slack;                      // span length / chord
    float stiffness;                  // 0 chain .. 1 (bending length 50 widths)
    float slack_variation;            // random change of each span's slack, fraction of (slack - 1)
    int32_t lp_sides;
    float lp_angle;                   // low poly: a ring each time the cable turns this many degrees
    int32_t hp_sides;
    float hp_step;                    // high poly: ring spacing / width
    int32_t pattern;                  // 0 none, knurl shape + 1 (1..12), 13 foil, 14 flex duct, 15 spiral seam
    float pattern_pitch, pattern_height;  // fractions of the width
    float pattern_size;
    int32_t pattern_direction, pattern_invert;
    int32_t caps, seed;
    float joint_spacing;              // high poly: a joint every this many widths (0 = none)
    float joint_length, joint_height; // in widths
} McCableParams;
typedef struct McCableSpline {
    const float* knots;               // 9 floats per knot: in handle, point, out handle (absolute; no handle = the point)
    int32_t knot_count;
    int32_t closed;
} McCableSpline;
typedef struct McCable McCable;
// gravity: 3 floats, the down direction in the splines' space. high: 0 low poly, 1 high poly. NULL when no spline
// has two knots.
McCable* mc_cable_build(const McCableParams* params, const McCableSpline* splines, int32_t spline_count, const float* gravity,
                        int32_t high);
// Faces counter-clockwise from outside; uvs have their own indexing (face_uvs aligned with face_verts); smoothing
// group per face. Valid until mc_cable_free.
void mc_cable_result(const McCable* cable, int32_t* point_count, const float** points, int32_t* face_count,
                     const int32_t** face_sizes, const uint32_t** face_verts, int32_t* uv_count, const float** uvs,
                     const uint32_t** face_uvs, const uint32_t** face_smoothing);
void mc_cable_free(McCable* cable);
// Fingertip IK and anatomical finger limits (finger_ik.rs) for the SmartAnim finger controls. Matrices are Max
// Matrix3 rotation rows (9 floats); a joint's delta D is its Rotation_XYZ value (local = D * rest).
typedef struct McFinger McFinger;
// rig: 66 floats: per joint (0 = knuckle, or the thumb's CMC) its rest local TM in the parent control's frame (12, Max
// Matrix3 rows, translation last) and the game bone's rotation in the control's frame (9); then the fingertip end
// point in the last control's frame (3; only its length counts: the tip goes that far along the game bone).
McFinger* mc_finger_new(const float* rig, int32_t thumb);
void mc_finger_free(McFinger* finger);
// The fingertip IK drives, in the last control's frame (3 floats).
int32_t mc_finger_tip_point(const McFinger* finger, float* out);
// IK: out = the three joints' deltas (27 floats) putting the fingertip on target (3 floats, the hand control's
// frame) within the hard clamps; DIP = dip_ratio x PIP; mcp_min/max = the knuckle's (thumb: MCP's) flexion range.
int32_t mc_finger_solve(const McFinger* finger, const float* target, float dip_ratio, float mcp_min, float mcp_max,
                        float* out);
// FK limits: clamps joint's delta (9 floats) in place; returns 1 when it changed, 0 when it was within the limits.
int32_t mc_finger_clamp(const McFinger* finger, int32_t joint, float mcp_min, float mcp_max, float* delta);
// Anatomical degrees of a delta: flexion, spread, twist (thumb CMC: from its rest pose).
int32_t mc_finger_angles(const McFinger* finger, int32_t joint, const float* delta, float* out);
// CAT .rig preset text rebuilding the skeleton with game bone names. NULL on failure.
char* mc_skeleton_cat_rig(const McSkeleton* skeleton);
void mc_string_free(char* text);

#ifdef __cplusplus
}
#endif
