// SPDX-License-Identifier: MIT
//! The passes on Windows' software adapter: the depth and motion generation is handed for a warped
//! frame, held against those of the same scene seen from the newest view.
use super::geometry::{IDENTITY, Matrix, Projection, rigid_inverse, single, uncovered, wide};
use super::*;
use rsf_game_sys::camera_math::{inverse_4x4, multiply_4x4};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const WIDTH: usize = 256;
const HEIGHT: usize = 144;
const COPY_FROM: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
const COPY_TO: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;

struct Device {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
}

impl Device {
    fn new() -> Self {
        unsafe {
            // Where Windows has the debug layer, its errors count.
            let mut debug: Option<ID3D12Debug> = None;
            if D3D12GetDebugInterface(&mut debug).is_ok() {
                debug.unwrap().EnableDebugLayer();
            }
            let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
            let adapter: IDXGIAdapter1 = factory.EnumWarpAdapter().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            let device = device.unwrap();
            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let desc = D3D12_COMMAND_QUEUE_DESC {
                Type: kind,
                ..Default::default()
            };
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
            Self {
                queue: device.CreateCommandQueue(&desc).unwrap(),
                list: device.CreateCommandList(0, kind, &allocator, None).unwrap(),
                allocator,
                device,
            }
        }
    }

    fn resource(
        &self,
        desc: &D3D12_RESOURCE_DESC,
        heap: D3D12_HEAP_TYPE,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let raw = crate::d3d12_host::committed_resource(&self.device, heap, desc, state);
        assert!(!raw.is_null());
        unsafe { ID3D12Resource::from_raw(raw) }
    }

    fn buffer(&self, heap: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let mut desc =
            crate::d3d12_host::texture_desc((ROW * HEIGHT) as u32, 1, DXGI_FORMAT_UNKNOWN);
        desc.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        self.resource(&desc, heap, state)
    }

    fn texture(&self, texels: &[u32], format: DXGI_FORMAT) -> ID3D12Resource {
        let desc = crate::d3d12_host::texture_desc(WIDTH as u32, HEIGHT as u32, format);
        let texture = self.resource(&desc, D3D12_HEAP_TYPE_DEFAULT, COPY_TO);
        let from = self.buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
        unsafe {
            let mut at = std::ptr::null_mut();
            from.Map(0, None, Some(&mut at)).unwrap();
            for (y, row) in texels.chunks(WIDTH).enumerate() {
                let to = at.cast::<u8>().add(y * ROW).cast::<u32>();
                std::ptr::copy_nonoverlapping(row.as_ptr(), to, WIDTH);
            }
            from.Unmap(0, None);
            let (to, source) = (whole(&texture), rows_of(&from, format));
            self.list.CopyTextureRegion(&to, 0, 0, 0, &source, None);
            self.list
                .ResourceBarrier(&[transition_barrier(&texture, COPY_TO, SAMPLED)]);
        }
        self.run();
        texture
    }

    fn read(&self, texture: &ID3D12Resource, format: DXGI_FORMAT) -> Vec<u32> {
        let to = self.buffer(D3D12_HEAP_TYPE_READBACK, COPY_TO);
        unsafe {
            self.list
                .ResourceBarrier(&[transition_barrier(texture, SAMPLED, COPY_FROM)]);
            let (rows, source) = (rows_of(&to, format), whole(texture));
            self.list.CopyTextureRegion(&rows, 0, 0, 0, &source, None);
            self.run();
            let mut at = std::ptr::null_mut();
            to.Map(0, None, Some(&mut at)).unwrap();
            let mut out = Vec::new();
            for y in 0..HEIGHT {
                let row = at.cast::<u8>().add(y * ROW).cast::<u32>();
                out.extend_from_slice(std::slice::from_raw_parts(row, WIDTH));
            }
            to.Unmap(0, None);
            out
        }
    }

    unsafe fn debugged(&self) {
        let Ok(layer) = self.device.cast::<ID3D12InfoQueue>() else {
            return;
        };
        for index in 0..unsafe { layer.GetNumStoredMessages() } {
            let mut bytes = 0;
            unsafe { layer.GetMessage(index, None, &mut bytes) }.unwrap();
            let mut room = vec![0_u64; bytes.div_ceil(8)];
            let message = room.as_mut_ptr().cast::<D3D12_MESSAGE>();
            unsafe { layer.GetMessage(index, Some(message), &mut bytes) }.unwrap();
            let message = unsafe { &*message };
            let text = unsafe { CStr::from_ptr(message.pDescription.cast()) };
            assert!(
                message.Severity.0 > D3D12_MESSAGE_SEVERITY_ERROR.0,
                "{}",
                text.to_string_lossy()
            );
        }
    }

    /// Runs what is recorded and waits, ten seconds at most.
    fn run(&self) {
        unsafe {
            self.list.Close().unwrap();
            self.queue
                .ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            self.queue.Signal(&fence, 1).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            assert_eq!(WaitForSingleObject(event, 10_000).0, 0);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            self.device.GetDeviceRemovedReason().unwrap();
            self.debugged();
            self.allocator.Reset().unwrap();
            self.list.Reset(&self.allocator, None).unwrap();
        }
    }
}

/// Bytes of a row in a buffer; every format here has four to a texel.
const ROW: usize = WIDTH * 4;
const _: () = assert!(ROW.is_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize));

type Place = D3D12_TEXTURE_COPY_LOCATION;

fn lent(resource: &ID3D12Resource) -> std::mem::ManuallyDrop<Option<ID3D12Resource>> {
    std::mem::ManuallyDrop::new(Some(unsafe { ID3D12Resource::from_raw(resource.as_raw()) }))
}

fn whole(texture: &ID3D12Resource) -> Place {
    Place {
        pResource: lent(texture),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

fn rows_of(buffer: &ID3D12Resource, format: DXGI_FORMAT) -> Place {
    Place {
        pResource: lent(buffer),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: WIDTH as u32,
                    Height: HEIGHT as u32,
                    Depth: 1,
                    RowPitch: ROW as u32,
                },
            },
        },
    }
}

fn clip() -> Matrix {
    let (near, far) = (0.1, 1000.0);
    let y = 1.0 / 30f64.to_radians().tan();
    let mut m = [0.0; 16];
    (m[0], m[5], m[10], m[11], m[14]) = (
        y * 9.0 / 16.0,
        y,
        near / (far - near),
        -1.0,
        near * far / (far - near),
    );
    m
}

/// A view turned to the right by so many degrees, about a point three in front of it.
fn swung(degrees: f64) -> Matrix {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let mut m = IDENTITY;
    (m[0], m[2], m[8], m[10]) = (cos, -sin, sin, cos);
    (m[12], m[14]) = (3.0 * sin, 3.0 * cos - 3.0);
    m
}

fn times(v: [f64; 4], m: &Matrix) -> [f64; 4] {
    std::array::from_fn(|c| (0..4).map(|r| v[r] * m[r * 4 + c]).sum())
}

fn device_coordinates(x: usize, y: usize) -> [f64; 2] {
    [
        2.0 * (x as f64 + 0.5) / WIDTH as f64 - 1.0,
        1.0 - 2.0 * (y as f64 + 0.5) / HEIGHT as f64,
    ]
}

/// The point of the world a view sees there, the world being the rendered view's space: a board
/// three in front, half a unit to each side, and a wall at twenty.
fn seen(from_world: &Matrix, at: [f64; 2]) -> [f64; 4] {
    let to_world = rigid_inverse(from_world);
    let m = clip();
    let ray = times([at[0] / m[0], at[1] / m[5], -1.0, 0.0], &to_world);
    let eye = &to_world[12..15];
    let hit = |z: f64| {
        let t = (z - eye[2]) / ray[2];
        [eye[0] + ray[0] * t, eye[1] + ray[1] * t, z, 1.0]
    };
    let board = hit(-3.0);
    if board[0].abs() < 0.5 && board[1].abs() < 0.5 {
        board
    } else {
        hit(-20.0)
    }
}

fn shown(point: [f64; 4], from_world: &Matrix) -> ([f64; 2], f64) {
    let h = times(times(point, from_world), &clip());
    ([h[0] / h[3], h[1] / h[3]], h[2] / h[3])
}

fn pixels(from: [f64; 2], to: [f64; 2]) -> [f64; 2] {
    [
        (to[0] - from[0]) * WIDTH as f64 / 2.0,
        (from[1] - to[1]) * HEIGHT as f64 / 2.0,
    ]
}

fn half(value: f64) -> u32 {
    // Small numbers of sixteen bits, rounded toward zero.
    let bits = (value as f32).to_bits();
    let exponent = (bits >> 23 & 0xff) as i32 - 112;
    if exponent <= 0 {
        return bits >> 16 & 0x8000;
    }
    bits >> 16 & 0x8000 | (exponent as u32) << 10 | bits >> 13 & 0x3ff
}

fn whole_number(half: u32) -> f64 {
    let exponent = half >> 10 & 0x1f;
    if exponent == 0 {
        return 0.0;
    }
    f64::from(f32::from_bits(
        (half & 0x8000) << 16 | (exponent + 112) << 23 | (half & 0x3ff) << 13,
    ))
}

/// The world seen by the rendered view, the one before it (a degree further left) and what each was
/// shown as: two degrees and one further right.
#[test]
fn generation_is_handed_the_depth_and_motion_of_the_newest_view() {
    let gpu = Device::new();
    let to_clip = clip();
    let before = swung(-1.0);
    let (newest, last) = (swung(2.0), swung(1.0));
    let mut depth = Vec::new();
    let mut motion = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = device_coordinates(x, y);
            let point = seen(&IDENTITY, at);
            depth.push((shown(point, &IDENTITY).1 as f32).to_bits());
            let [mx, my] = pixels(at, shown(point, &before).0);
            motion.push(half(mx) | half(my) << 16);
        }
    }
    let depth = gpu.texture(&depth, DXGI_FORMAT_R32_FLOAT);
    let motion = gpu.texture(&motion, DXGI_FORMAT_R16G16_FLOAT);
    let picture = gpu.texture(
        &vec![0xc000_0000; WIDTH * HEIGHT],
        DXGI_FORMAT_R10G10B10A2_UNORM,
    );

    let from_clip = inverse_4x4(&to_clip).unwrap();
    let mut record: Record = unsafe { std::mem::zeroed() };
    (record.output_width, record.output_height) = (WIDTH as u32, HEIGHT as u32);
    (record.render_width, record.render_height) = (WIDTH as u32, HEIGHT as u32);
    record.camera.view_to_clip = single(&to_clip);
    record.camera.clip_to_view = single(&from_clip);
    record.camera.clip_to_previous_clip =
        single(&multiply_4x4(&multiply_4x4(&from_clip, &before), &to_clip));
    let mut frame: Frame = unsafe { std::mem::zeroed() };
    (frame.generate, frame.record) = (1, &record);
    (frame.picture, frame.picture_state) = (picture.as_raw(), SAMPLED.0 as u32);
    frame.picture_format = DXGI_FORMAT_R10G10B10A2_UNORM.0 as u32;
    (frame.depth, frame.motion) = (depth.as_raw(), motion.as_raw());
    (frame.motion_scale_x, frame.motion_scale_y) = (1.0, 1.0);
    frame.view_to_newest_view = single(&newest);
    let projection = Projection::of(&to_clip).unwrap();
    let past = Past {
        session: 0,
        from_clip,
        to_clip,
        newest: last,
        shown: projection.map(&last),
        uncovered: uncovered(&projection.map(&rigid_inverse(&last))).unwrap(),
    };
    let mut owner = None;
    let (plan, textures) = attempt(&mut owner, &gpu.list, &frame, &record, Some(&past))
        .unwrap_or_else(|reason| panic!("not warped: {reason}"));
    gpu.run();
    let found_depth = gpu.read(&textures.depth, DXGI_FORMAT_R32_FLOAT);
    let found_motion = gpu.read(&textures.motion, DXGI_FORMAT_R16G16_FLOAT);

    // The last picture was seen from the view before this one, moved on by its own warp.
    let last = multiply_4x4(&before, &last);
    let moved = warped_record(&record, &newest, Some(&past));
    let band = plan.uncovered.iter().fold(0.0, |a: f64, &b| a.max(b)) * 3.0 + 0.05;
    let (mut board, mut wall, mut most) = (0, 0, [0.0_f64; 3]);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = device_coordinates(x, y);
            if at.iter().any(|v| v.abs() > 1.0 - band) {
                continue;
            }
            let point = seen(&newest, at);
            // Not beside an outline, nor where the wall was hidden from the rendered view.
            let beside = [[-3.0, 0.0], [3.0, 0.0], [0.0, -3.0], [0.0, 3.0]]
                .iter()
                .any(|by| {
                    let near = [
                        at[0] + by[0] * 2.0 / WIDTH as f64,
                        at[1] + by[1] * 2.0 / HEIGHT as f64,
                    ];
                    seen(&newest, near)[2] != point[2]
                        || seen(&IDENTITY, {
                            let there = shown(point, &IDENTITY).0;
                            [
                                there[0] + by[0] * 2.0 / WIDTH as f64,
                                there[1] + by[1] * 2.0 / HEIGHT as f64,
                            ]
                        })[2]
                            != point[2]
                });
            if beside {
                continue;
            }
            *(if point[2] == -3.0 {
                &mut board
            } else {
                &mut wall
            }) += 1;
            let index = y * WIDTH + x;
            let (_, deep) = shown(point, &newest);
            let expected = pixels(at, shown(point, &last).0);
            let found = [found_motion[index] & 0xffff, found_motion[index] >> 16].map(whole_number);
            most[0] =
                most[0].max((f64::from(f32::from_bits(found_depth[index])) / deep - 1.0).abs());
            let off = (found[0] - expected[0]).hypot(found[1] - expected[1]);
            most[1] = most[1].max(off);
            // The camera alone says the same of a still world.
            let h = times(
                [at[0], at[1], deep, 1.0],
                &wide(&moved.camera.clip_to_previous_clip),
            );
            let by_camera = pixels(at, [h[0] / h[3], h[1] / h[3]]);
            most[2] = most[2].max((by_camera[0] - expected[0]).hypot(by_camera[1] - expected[1]));
        }
    }
    println!(
        "board {board}, wall {wall}: depth {:.5}, motion {:.4} px, camera {:.5} px",
        most[0], most[1], most[2]
    );
    assert!(board > 500 && wall > 5000);
    assert!(
        most[0] < 0.01 && most[1] < 0.15 && most[2] < 0.01,
        "{most:?}"
    );
}
