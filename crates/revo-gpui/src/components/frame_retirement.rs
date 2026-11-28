//! Releases the GPU textures of video frames that are no longer shown.
//!
//! GPUI uploads every [`RenderImage`] into its sprite atlas on first paint and
//! keeps it until `Window::drop_image`. A stream of frames, each a new image,
//! would otherwise grow GPU memory for as long as the preview runs.

use std::sync::Arc;

use gpui::{RenderImage, Window};

/// Renders an image must sit out before its texture is destroyed. The scene
/// being displayed, and the GPU frame in flight behind it, may still use it.
const IDLE_RENDERS: u8 = 3;

/// Tracks the frames one view has rendered. Call [`Self::rendered`] from
/// `render` with every frame that render shows.
#[derive(Default)]
pub struct FrameRetirement {
    frames: Vec<(Arc<RenderImage>, u8)>,
}

impl FrameRetirement {
    pub fn rendered<'a>(
        &mut self,
        shown: impl IntoIterator<Item = &'a Arc<RenderImage>>,
        window: &mut Window,
    ) {
        for image in self.advance(shown) {
            let _ = window.drop_image(image);
        }
    }

    /// Records one render and returns the frames that can be released.
    fn advance<'a>(
        &mut self,
        shown: impl IntoIterator<Item = &'a Arc<RenderImage>>,
    ) -> Vec<Arc<RenderImage>> {
        for (_, idle) in &mut self.frames {
            *idle += 1;
        }
        for image in shown {
            match self
                .frames
                .iter_mut()
                .find(|(known, _)| Arc::ptr_eq(known, image))
            {
                Some((_, idle)) => *idle = 0,
                None => self.frames.push((Arc::clone(image), 0)),
            }
        }
        let mut released = Vec::new();
        self.frames.retain(|(image, idle)| {
            let keep = *idle < IDLE_RENDERS;
            if !keep {
                released.push(Arc::clone(image));
            }
            keep
        });
        released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Arc<RenderImage> {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]))
    }

    #[test]
    fn frames_are_released_once_after_sitting_out_renders() {
        let mut retirement = FrameRetirement::default();
        let (old, new) = (frame(), frame());
        assert!(retirement.advance([&old]).is_empty());
        for _ in 1..IDLE_RENDERS {
            assert!(retirement.advance([&new]).is_empty());
        }
        let released = retirement.advance([&new]);
        assert!(released.len() == 1 && Arc::ptr_eq(&released[0], &old));
        assert!(retirement.advance([&new]).is_empty());
    }

    #[test]
    fn a_frame_that_stays_or_comes_back_is_kept() {
        let mut retirement = FrameRetirement::default();
        let image = frame();
        for _ in 0..20 {
            assert!(retirement.advance([&image, &image]).is_empty());
        }
        assert!(retirement.advance([]).is_empty());
        assert!(retirement.advance([&image]).is_empty());
        assert_eq!(retirement.frames.len(), 1);
    }

    #[test]
    fn a_long_stream_holds_a_bounded_number_of_frames() {
        let mut retirement = FrameRetirement::default();
        let mut released = 0;
        for _ in 0..1000 {
            released += retirement.advance([&frame()]).len();
            assert!(retirement.frames.len() <= IDLE_RENDERS as usize);
        }
        assert_eq!(released, 1000 - IDLE_RENDERS as usize);
    }
}
