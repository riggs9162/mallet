// The grid drawn on brush faces in the 3D views (Map > Show 3D Grid), shared by the
// textured view and the lighting preview.
//
// A face shows the lines of the two world axes that run most along it: those across the
// axis its normal points most along. The Block tool and a paste choose the plane they snap
// in the same way, so the lines are where things land. Lines are about a pixel wide
// whatever the distance, with a dark rim so they read on light and dark textures alike,
// and each kind of line fades out as its cells get too small on screen to tell apart.

// The size of a cell on screen, in pixels, from which its lines show in full. At half of
// it they are gone.
const GRID_FULL_PIXELS: f32 = 10.0;
// How much of the pixel under the middle of a line takes the line's colour: x for
// ordinary lines, y for highlighted ones and z for major ones.
const GRID_STRENGTH: vec3<f32> = vec3<f32>(0.22, 0.38, 0.75);
// How much the rim of a line darkens what is under it, as a share of the line's strength.
const GRID_RIM: f32 = 0.55;
const GRID_COLOR: vec3<f32> = vec3<f32>(0.9, 0.93, 1.0);
const GRID_MAJOR_COLOR: vec3<f32> = vec3<f32>(1.0, 0.55, 0.15);
// How much more a normal has to point along a later axis than an earlier one for the
// later one to count, so a face at 45 degrees keeps to one pair of axes all over.
const GRID_TIE: f32 = 0.0001;

// How much of a pixel the lines `spacing` units apart cover: x by their middles, y by
// their middles and rims. `coords` are the two world coordinates along the face and
// `per_pixel` is how far each of them changes across one pixel.
fn grid_cover(coords: vec2<f32>, per_pixel: vec2<f32>, spacing: f32) -> vec2<f32> {
    let away = abs(fract(coords / spacing + 0.5) - 0.5) * spacing / per_pixel;
    let cells = spacing / per_pixel;
    let shown = clamp(cells * (2.0 / GRID_FULL_PIXELS) - 1.0, vec2<f32>(0.0), vec2<f32>(1.0));
    let middle = clamp(1.0 - away, vec2<f32>(0.0), vec2<f32>(1.0)) * shown;
    let rim = clamp(2.0 - away, vec2<f32>(0.0), vec2<f32>(1.0)) * shown;
    return vec2<f32>(max(middle.x, middle.y), max(rim.x, rim.y));
}

// `color` with the grid drawn over it at the point `world` of a face that points along
// `normal`. `per_pixel` is how far the point moves across one pixel along each world
// axis, which the caller takes before it branches or discards. `grid` is the units
// between lines (0 for no grid), between highlighted lines and between major lines, each
// of the last two 0 for none.
fn gridded(
    color: vec3<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
    per_pixel: vec3<f32>,
    grid: vec3<f32>,
) -> vec3<f32> {
    if (grid.x <= 0.0) {
        return color;
    }
    let facing = abs(normal);
    var coords = world.yz;
    var spread = per_pixel.yz;
    var most = facing.x;
    if (facing.y > most + GRID_TIE) {
        coords = world.xz;
        spread = per_pixel.xz;
        most = facing.y;
    }
    if (facing.z > most + GRID_TIE) {
        coords = world.xy;
        spread = per_pixel.xy;
    }
    spread = max(spread, vec2<f32>(0.000001));
    var cover = grid_cover(coords, spread, grid.x) * GRID_STRENGTH.x;
    var line_color = GRID_COLOR;
    if (grid.y > 0.0) {
        cover = max(cover, grid_cover(coords, spread, grid.y) * GRID_STRENGTH.y);
    }
    if (grid.z > 0.0) {
        let major = grid_cover(coords, spread, grid.z);
        cover = max(cover, major * GRID_STRENGTH.z);
        line_color = mix(line_color, GRID_MAJOR_COLOR, major.x);
    }
    let rimmed = color * (1.0 - cover.y * GRID_RIM);
    return mix(rimmed, line_color, cover.x);
}
