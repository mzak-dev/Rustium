// Infinite-looking ground grid on y = 0, faded towards its edge.
struct GridOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> GridOutput {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let point = camera.grid.zw + corners[index] * camera.grid.y;
    var out: GridOutput;
    out.clip = camera.view_proj * vec4<f32>(point.x, 0.0, point.y, 1.0);
    out.world = point;
    return out;
}

// Ben Golus' "best darn grid": lines are never thinner than a pixel (thin ones fade instead of aliasing), and where the
// cells shrink below a pixel the grid melts into its average coverage, so there is no moire in the distance.
// `coord` is in cells; `line_width` is the line's width in cells.
fn line_strength(coord: vec2<f32>, line_width: f32) -> f32 {
    let dx = dpdx(coord);
    let dy = dpdy(coord);
    let deriv = vec2<f32>(length(vec2<f32>(dx.x, dy.x)), length(vec2<f32>(dx.y, dy.y)));
    let width = vec2<f32>(line_width);
    let draw = clamp(width, deriv, vec2<f32>(0.5));
    let aa = deriv * 1.5;
    // Distance to the nearest line, in cells.
    let distance = vec2<f32>(0.5) - abs(fract(coord) - vec2<f32>(0.5));
    var grid = vec2<f32>(1.0) - smoothstep(draw * 0.5 - aa * 0.5, draw * 0.5 + aa * 0.5, distance);
    grid *= saturate(width / draw);
    grid = mix(grid, width, saturate(deriv * 2.0 - vec2<f32>(1.0)));
    return mix(grid.x, 1.0, grid.y);
}

@fragment
fn fs_main(in: GridOutput) -> @location(0) vec4<f32> {
    let minor = line_strength(in.world, 0.03);
    let major = line_strength(in.world / camera.grid.x, 0.02);
    let fade = 1.0 - smoothstep(camera.grid.y * 0.35, camera.grid.y, distance(in.world, camera.grid.zw));
    var color = vec3<f32>(1.0);
    var alpha = max(minor * 0.05, major * 0.13);
    let axis_width = fwidth(in.world) * 1.5;
    if (abs(in.world.y) < axis_width.y) {
        color = vec3<f32>(0.93, 0.36, 0.30);
        alpha = 0.5;
    } else if (abs(in.world.x) < axis_width.x) {
        color = vec3<f32>(0.33, 0.55, 0.95);
        alpha = 0.5;
    }
    return vec4<f32>(color, alpha * fade);
}
