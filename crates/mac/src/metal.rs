//! Draws scenes with Metal: one pipeline and one draw call.

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_foundation::NSString;
use objc2_metal::*;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use remex_ui::atlas::{self, Atlas};
use remex_ui::{Instance, Scene};
use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

type Object<T> = Retained<ProtocolObject<T>>;

/// What a window shows.
pub type Picture = Object<dyn MTLTexture>;

/// Lets the system take the memory of a picture that nobody sees, or not
/// anymore. Until it needs the memory the picture stays as it is.
pub fn set_reclaimable(p: &Picture, on: bool) {
    p.setPurgeableState(if on { MTLPurgeableState::Volatile } else { MTLPurgeableState::NonVolatile });
}

/// What takes a while to create, and can be created on another thread.
pub struct Device {
    pub device: Object<dyn MTLDevice>,
    queue: Object<dyn MTLCommandQueue>,
    pipeline: Object<dyn MTLRenderPipelineState>,
}

// Safety: Metal allows the use of these objects from any thread.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

impl Device {
    pub fn new() -> Result<Device, String> {
        autoreleasepool(|_| {
            let device =
                MTLCreateSystemDefaultDevice().ok_or("there is no graphics device that supports Metal")?;
            let queue = device.newCommandQueue().ok_or("no command queue")?;
            let source = NSString::from_str(include_str!("shaders.metal"));
            let text = |e: Retained<objc2_foundation::NSError>| e.localizedDescription().to_string();
            let library = device.newLibraryWithSource_options_error(&source, None).map_err(text)?;
            let function =
                |name: &str| library.newFunctionWithName(&NSString::from_str(name)).ok_or("no function");
            let d = MTLRenderPipelineDescriptor::new();
            d.setVertexFunction(Some(&*function("vertex_main")?));
            d.setFragmentFunction(Some(&*function("fragment_main")?));
            let target = unsafe { d.colorAttachments().objectAtIndexedSubscript(0) };
            target.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
            target.setBlendingEnabled(true);
            target.setSourceRGBBlendFactor(MTLBlendFactor::One);
            target.setSourceAlphaBlendFactor(MTLBlendFactor::One);
            target.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
            target.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
            let pipeline = device.newRenderPipelineStateWithDescriptor_error(&d).map_err(text)?;
            Ok(Device { device, queue, pipeline })
        })
    }

    fn texture(
        &self,
        format: MTLPixelFormat,
        w: usize,
        h: usize,
        usage: MTLTextureUsage,
    ) -> Object<dyn MTLTexture> {
        let d = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                format, w, h, false,
            )
        };
        d.setUsage(usage);
        d.setStorageMode(MTLStorageMode::Shared);
        self.device.newTextureWithDescriptor(&d).expect("enough memory for a texture")
    }
}

pub struct Renderer {
    pub device: Device,
    /// Coverage and colors, for one state of the atlas.
    textures: RefCell<[Option<Object<dyn MTLTexture>>; 2]>,
    generation: Cell<u64>,
    /// Used in turns so that no frame changes what another one still reads.
    buffers: RefCell<Vec<(Object<dyn MTLBuffer>, usize)>>,
    next: Cell<usize>,
}

const FRAMES: usize = 4;

/// Copies what a texture holds to the top of a higher one.
fn copy(from: &ProtocolObject<dyn MTLTexture>, to: &ProtocolObject<dyn MTLTexture>, bytes: usize) {
    let (width, height) = (from.width(), from.height());
    let region =
        MTLRegion { origin: MTLOrigin { x: 0, y: 0, z: 0 }, size: MTLSize { width, height, depth: 1 } };
    let mut pixels = vec![0u8; width * height * bytes];
    let p = NonNull::from(&mut pixels[0]).cast();
    unsafe {
        from.getBytes_bytesPerRow_fromRegion_mipmapLevel(p, width * bytes, region, 0);
        to.replaceRegion_mipmapLevel_withBytes_bytesPerRow(region, 0, p, width * bytes);
    }
}

impl Renderer {
    pub fn new(device: Device) -> Renderer {
        Renderer {
            device,
            textures: RefCell::default(),
            generation: Cell::new(0),
            buffers: RefCell::default(),
            next: Cell::new(0),
        }
    }

    /// Copies new glyphs to the textures.
    fn upload(&self, atlas: &Atlas, generation: u64) {
        let mut textures = self.textures.borrow_mut();
        if self.generation.replace(generation) != generation {
            // Frames on their way still use the old ones.
            *textures = Default::default();
        }
        let heights = atlas.heights();
        for (i, list) in atlas.take_uploads().into_iter().enumerate() {
            let (format, bytes) =
                if i == 0 { (MTLPixelFormat::R8Unorm, 1) } else { (MTLPixelFormat::BGRA8Unorm, 4) };
            let (w, h) = if heights[i] == 0 { (1, 1) } else { (atlas::SIZE, heights[i]) };
            if textures[i].as_ref().is_none_or(|t| t.height() < h) {
                let new = self.device.texture(format, w, h, MTLTextureUsage::ShaderRead);
                if let Some(old) = textures[i].replace(new).filter(|t| t.width() == w) {
                    copy(&old, textures[i].as_ref().expect("just created"), bytes);
                }
            }
            let texture = textures[i].as_ref().expect("just created");
            for u in list {
                let region = MTLRegion {
                    origin: MTLOrigin { x: u.x, y: u.y, z: 0 },
                    size: MTLSize { width: u.w, height: u.h, depth: 1 },
                };
                let pixels = NonNull::from(&u.pixels[0]).cast();
                unsafe {
                    texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(region, 0, pixels, u.w * bytes);
                }
            }
        }
    }

    fn buffer(&self, instances: &[Instance]) -> Object<dyn MTLBuffer> {
        let bytes = std::mem::size_of_val(instances).max(16);
        let i = self.next.get();
        self.next.set((i + 1) % FRAMES);
        let mut buffers = self.buffers.borrow_mut();
        if buffers.get(i).is_none_or(|b| b.1 < bytes) {
            let size = (bytes * 5 / 4).next_multiple_of(1 << 14);
            let options = MTLResourceOptions::StorageModeShared;
            let new = self.device.device.newBufferWithLength_options(size, options).expect("enough memory");
            if i < buffers.len() { buffers[i] = (new, size) } else { buffers.push((new, size)) }
        }
        let b = buffers[i.min(buffers.len() - 1)].0.clone();
        // Safety: the buffer is large enough, and no frame reads it anymore.
        unsafe {
            std::ptr::copy_nonoverlapping(instances.as_ptr(), b.contents().as_ptr().cast(), instances.len());
        }
        b
    }

    fn encode(&self, scene: &Scene, target: &ProtocolObject<dyn MTLTexture>) -> Object<dyn MTLCommandBuffer> {
        let commands = self.device.queue.commandBuffer().expect("the queue is alive");
        let pass = MTLRenderPassDescriptor::new();
        let c = scene.background;
        let attachment = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
        attachment.setTexture(Some(target));
        attachment.setLoadAction(MTLLoadAction::Clear);
        attachment.setStoreAction(MTLStoreAction::Store);
        let [red, green, blue] = [c.r, c.g, c.b].map(f64::from);
        attachment.setClearColor(MTLClearColor { red, green, blue, alpha: 1.0 });
        let e = commands.renderCommandEncoderWithDescriptor(&pass).expect("the pass is complete");
        if !scene.instances.is_empty() {
            let buffer = self.buffer(&scene.instances);
            let mut size = [target.width() as f32, target.height() as f32];
            let textures = self.textures.borrow();
            unsafe {
                e.setRenderPipelineState(&self.device.pipeline);
                e.setVertexBuffer_offset_atIndex(Some(&buffer), 0, 0);
                e.setVertexBytes_length_atIndex(NonNull::from(&mut size).cast(), 8, 1);
                e.setFragmentBuffer_offset_atIndex(Some(&buffer), 0, 0);
                for (i, t) in textures.iter().enumerate() {
                    e.setFragmentTexture_atIndex(t.as_deref(), i);
                }
                e.drawPrimitives_vertexStart_vertexCount_instanceCount(
                    MTLPrimitiveType::TriangleStrip,
                    0,
                    4,
                    scene.instances.len(),
                );
            }
        }
        e.endEncoding();
        commands
    }

    /// Forgets what the next frame can make again.
    pub fn rest(&self) {
        self.buffers.borrow_mut().clear();
        self.next.set(0);
    }

    /// Shows a scene, and returns nothing if there is no image to draw to.
    /// While a window is resized the frame has to appear together with the new
    /// size of the window.
    pub fn present(
        &self,
        scene: &Scene,
        atlas: &Atlas,
        generation: u64,
        layer: &CAMetalLayer,
        resizing: bool,
    ) -> Option<Picture> {
        autoreleasepool(|_| {
            self.upload(atlas, generation);
            let drawable = layer.nextDrawable()?;
            let picture = drawable.texture();
            let commands = self.encode(scene, &picture);
            if resizing {
                commands.commit();
                commands.waitUntilScheduled();
                drawable.present();
            } else {
                commands.presentDrawable(ProtocolObject::from_ref(&*drawable));
                commands.commit();
            }
            Some(picture)
        })
    }

    /// Draws a scene into memory, as rows of RGBA.
    pub fn capture(&self, scene: &Scene, atlas: &Atlas, generation: u64, w: usize, h: usize) -> Vec<u8> {
        autoreleasepool(|_| {
            self.upload(atlas, generation);
            let target = self.device.texture(MTLPixelFormat::BGRA8Unorm, w, h, MTLTextureUsage::RenderTarget);
            let commands = self.encode(scene, &target);
            commands.commit();
            commands.waitUntilCompleted();
            let mut out = vec![0u8; w * h * 4];
            let region = MTLRegion {
                origin: MTLOrigin { x: 0, y: 0, z: 0 },
                size: MTLSize { width: w, height: h, depth: 1 },
            };
            let pixels = NonNull::from(&mut out[0]).cast();
            unsafe { target.getBytes_bytesPerRow_fromRegion_mipmapLevel(pixels, w * 4, region, 0) };
            out.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            out
        })
    }
}
