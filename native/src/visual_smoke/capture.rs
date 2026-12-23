//! GPUI 0.2.2's test windows discard their scenes, and real windows do not expose pixels.
//! Drive its AppKit layer callback on an unshown window. The two scoped Metal hooks let us
//! copy the actual drawable from GPUI's own command buffer, before it presents that frame.

use std::cell::RefCell;
use std::io::Write as _;
use std::mem;
use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context as _, Result, ensure};
use gpui::Window;
use metal::foreign_types::ForeignTypeRef as _;
use metal::{
    Buffer, CommandBuffer, CommandBufferRef, MTLBlitOption, MTLCommandBufferStatus, MTLOrigin,
    MTLPixelFormat, MTLResourceOptions, MTLSize, MetalDrawableRef, MetalLayerRef, Texture,
};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Method, Sel};
use objc2::{msg_send, sel};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(super) struct View(Retained<AnyObject>);

impl View {
    pub(super) fn from_window(window: &mut Window) -> Result<Self> {
        ensure!(!window.is_window_active(), "visual smoke window took focus");
        let handle = HasWindowHandle::window_handle(window)
            .map_err(|error| anyhow::anyhow!("could not get the native window handle: {error}"))?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            anyhow::bail!("visual smoke needs an AppKit window");
        };
        // SAFETY: The AppKit raw handle points to this live window's NSView. Own a reference
        // so the callback can run after we release GPUI's mutable window borrow.
        let view = unsafe { Retained::retain(handle.ns_view.cast::<AnyObject>().as_ptr()) }
            .context("missing GPUI NSView")?;
        // SAFETY: The raw handle returned an NSView, so these are AppKit selectors.
        let native_window: *mut AnyObject = unsafe { msg_send![&*view, window] };
        let visible: Bool = unsafe { msg_send![native_window, isVisible] };
        ensure!(!visible.as_bool(), "visual smoke window became visible");
        window.refresh();
        Ok(Self(view))
    }

    pub(super) fn initialize_backing(&self) {
        // Hidden views need not get AppKit's backing-change notification before the first
        // frame. GPUI uses it to size both the drawable and its intermediate path textures.
        // SAFETY: This is the AppKit NSView backing-change callback, called on the main thread.
        unsafe {
            let _: () = msg_send![&*self.0, viewDidChangeBackingProperties];
        }
    }

    pub(super) fn save(&self, path: &Path) -> Result<()> {
        let frame = autoreleasepool(|_| self.render())?;
        frame.save(path)
    }

    fn render(&self) -> Result<Frame> {
        // SAFETY: GPUI owns an AppKit NSView whose backing layer is its CAMetalLayer.
        let layer: *mut AnyObject = unsafe { msg_send![&*self.0, layer] };
        let layer = unsafe { layer.as_ref() }.context("GPUI NSView has no backing layer")?;
        let metal_class = AnyClass::get(c"CAMetalLayer").context("CAMetalLayer unavailable")?;
        let is_metal: Bool = unsafe { msg_send![layer, isKindOfClass: metal_class] };
        ensure!(is_metal.as_bool(), "GPUI did not create a CAMetalLayer");
        let has_callback: Bool =
            unsafe { msg_send![&*self.0, respondsToSelector: sel!(displayLayer:)] };
        ensure!(
            has_callback.as_bool(),
            "GPUI's displayLayer: callback is missing"
        );

        let next = layer
            .class()
            .instance_method(sel!(nextDrawable))
            .context("CAMetalLayer has no nextDrawable")?;
        let metal_layer = unsafe { MetalLayerRef::from_ptr(layer as *const AnyObject as *mut _) };
        let queue = metal_layer.device().new_command_queue();
        let sample_buffer = queue.new_command_buffer();
        // SAFETY: metal and objc2 are viewing the same live Objective-C object.
        let sample = unsafe { &*sample_buffer.as_ptr().cast::<AnyObject>() };
        let commit = sample
            .class()
            .instance_method(sel!(commit))
            .context("Metal command buffer has no commit")?;

        let framebuffer_only = metal_layer.framebuffer_only();
        metal_layer.set_framebuffer_only(false);
        // GPUI normally waits indefinitely for a drawable. A smoke run should fail if Metal
        // cannot allocate one while hidden (for example, without a graphical login session).
        let allows_timeout: Bool = unsafe { msg_send![layer, allowsNextDrawableTimeout] };
        unsafe {
            let _: () = msg_send![layer, setAllowsNextDrawableTimeout: Bool::YES];
        }
        CAPTURE.with_borrow_mut(|capture| {
            *capture = Some(Capture {
                layer: layer as *const AnyObject,
                texture: None,
                frame: None,
            });
        });
        {
            // SAFETY: Each replacement has the exact corresponding Objective-C method ABI.
            let _next = unsafe {
                Hook::install(
                    next,
                    mem::transmute::<NextDrawable, Imp>(next_drawable),
                    &NEXT,
                )
            };
            let _commit = unsafe {
                Hook::install(
                    commit,
                    mem::transmute::<Commit, Imp>(commit_buffer),
                    &COMMIT,
                )
            };
            // SAFETY: The registered GPUI callback has this signature. Invoke it outside the
            // App borrow: the callback re-enters GPUI to draw and present the pending frame.
            unsafe {
                let _: () = msg_send![&*self.0, displayLayer: layer];
            }
        }
        unsafe {
            let _: () = msg_send![layer, setAllowsNextDrawableTimeout: allows_timeout];
        }
        metal_layer.set_framebuffer_only(framebuffer_only);
        let capture = CAPTURE
            .take()
            .context("native frame capture was not armed")?;
        let frame = capture.frame.context("GPUI submitted no Metal frame")??;
        frame.command_buffer.wait_until_completed();
        ensure!(
            frame.command_buffer.status() == MTLCommandBufferStatus::Completed,
            "Metal frame did not complete: {:?}",
            frame.command_buffer.status()
        );
        Ok(frame)
    }
}

thread_local! {
    static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

struct Capture {
    layer: *const AnyObject,
    texture: Option<Texture>,
    frame: Option<Result<Frame>>,
}

struct Hook<'a>(&'a Method, Imp);

impl<'a> Hook<'a> {
    unsafe fn install(method: &'a Method, replacement: Imp, original: &OnceLock<Imp>) -> Self {
        // Publish the old implementation first so calls on other threads can always forward.
        original.get_or_init(|| method.implementation());
        Self(method, unsafe { method.set_implementation(replacement) })
    }
}

impl Drop for Hook<'_> {
    fn drop(&mut self) {
        // SAFETY: Restore the same method's implementation before capture was armed.
        unsafe { self.0.set_implementation(self.1) };
    }
}

type NextDrawable = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject;
type Commit = unsafe extern "C-unwind" fn(*mut AnyObject, Sel);
static NEXT: OnceLock<Imp> = OnceLock::new();
static COMMIT: OnceLock<Imp> = OnceLock::new();

unsafe extern "C-unwind" fn next_drawable(layer: *mut AnyObject, selector: Sel) -> *mut AnyObject {
    // SAFETY: NEXT is the original implementation of nextDrawable.
    let original = unsafe { mem::transmute::<Imp, NextDrawable>(*NEXT.get().unwrap()) };
    let drawable = unsafe { original(layer, selector) };
    if !drawable.is_null() {
        CAPTURE.with_borrow_mut(|capture| {
            if let Some(capture) = capture.as_mut().filter(|c| std::ptr::eq(c.layer, layer)) {
                let drawable = unsafe { MetalDrawableRef::from_ptr(drawable.cast()) };
                capture.texture = Some(drawable.texture().to_owned());
            }
        });
    }
    drawable
}

unsafe extern "C-unwind" fn commit_buffer(buffer: *mut AnyObject, selector: Sel) {
    let texture = CAPTURE.with_borrow_mut(|capture| capture.as_mut()?.texture.take());
    if let Some(texture) = texture {
        let buffer = unsafe { CommandBufferRef::from_ptr(buffer.cast()) };
        let frame = Frame::encode(buffer, &texture);
        CAPTURE.with_borrow_mut(|capture| {
            if let Some(capture) = capture {
                capture.frame = Some(frame);
            }
        });
    }
    // SAFETY: COMMIT is the original implementation of commit. Forward exactly once.
    let original = unsafe { mem::transmute::<Imp, Commit>(*COMMIT.get().unwrap()) };
    unsafe { original(buffer, selector) };
}

struct Frame {
    command_buffer: CommandBuffer,
    pixels: Buffer,
    width: usize,
    height: usize,
    stride: usize,
}

impl Frame {
    fn encode(command_buffer: &CommandBufferRef, texture: &Texture) -> Result<Self> {
        ensure!(
            texture.pixel_format() == MTLPixelFormat::BGRA8Unorm,
            "unexpected GPUI drawable pixel format: {:?}",
            texture.pixel_format()
        );
        let width = texture.width();
        let height = texture.height();
        let stride = (width * 4).next_multiple_of(256);
        let pixels = texture
            .device()
            .new_buffer(stride * height, MTLResourceOptions::StorageModeShared);
        let blit = command_buffer.new_blit_command_encoder();
        blit.copy_from_texture_to_buffer(
            texture,
            0,
            0,
            MTLOrigin::default(),
            MTLSize::new(width, height, 1),
            &pixels,
            0,
            stride,
            0,
            MTLBlitOption::empty(),
        );
        blit.end_encoding();
        Ok(Self {
            command_buffer: command_buffer.to_owned(),
            pixels,
            width: width as usize,
            height: height as usize,
            stride: stride as usize,
        })
    }

    fn save(self, path: &Path) -> Result<()> {
        // SAFETY: Metal completed writing this shared buffer and no GPU or CPU writer remains.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                self.pixels.contents().cast::<u8>(),
                self.stride * self.height,
            )
        };
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().context("missing output directory")?)?;
        let mut encoder = png::Encoder::new(
            file.as_file_mut(),
            self.width.try_into()?,
            self.height.try_into()?,
        );
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header()?;
        let mut stream = writer.stream_writer()?;
        let mut row = vec![0; self.width * 4];
        let mut nonuniform = false;
        let first = &bytes[..4];
        for source in bytes.chunks_exact(self.stride) {
            for (bgra, rgba) in source.chunks_exact(4).zip(row.chunks_exact_mut(4)) {
                rgba.copy_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
                nonuniform |= bgra != first;
            }
            stream.write_all(&row)?;
        }
        ensure!(nonuniform, "GPUI rendered a blank frame");
        stream.finish()?;
        writer.finish()?;
        file.persist(path)?;
        Ok(())
    }
}
