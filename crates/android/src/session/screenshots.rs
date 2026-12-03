//! The frame source over scrcpy's stream: it knows when the screen changed
//! and the agent takes the picture (the stream is never decoded).

use std::sync::Arc;

use mirror::backend::{BackendError, EncodeRequest, FrameMeta, FrameSource};
use protocol::code;
use protocol::message::{Call, ImageFormat, Reply, ScreenshotParams};

use super::{Inner, SCREENSHOT_DEADLINE};
use crate::scrcpy::Link;

pub(crate) struct ScrcpyFrames {
    pub(crate) link: Link,
    pub(crate) inner: Arc<Inner>,
}

impl FrameSource for ScrcpyFrames {
    fn latest(&self) -> Option<FrameMeta> {
        self.link.latest()
    }

    /// The screen as the agent sees it now, whatever `request.seq` names: a
    /// frame's pixels are not kept. Its long edge is the request's, and the
    /// agent returns it upright, so the rotation is not applied again.
    fn encode(&mut self, request: &EncodeRequest) -> Result<Vec<u8>, BackendError> {
        let params = ScreenshotParams {
            format: Some(ImageFormat::JPEG),
            quality: Some(request.quality),
            max_dimension: Some(request.width.max(request.height)),
        };
        match self
            .inner
            .connection
            .call(Call::Screenshot(params), SCREENSHOT_DEADLINE)?
        {
            Reply::Screenshot(shot) => Ok(shot.data),
            _ => Err(BackendError::new(
                code::PROTOCOL_ERROR,
                "the agent answered a screenshot request with another result",
            )),
        }
    }
}
