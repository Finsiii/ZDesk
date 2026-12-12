use webrtc::{
    rtp::{extension::HeaderExtension, header::Header},
    rtp_transceiver::rtp_codec::RTCRtpParameters,
};
use webrtc_util::{
    Error, Result,
    marshal::{Marshal, MarshalSize},
};

pub(super) const URI: &str = "urn:zdesk:rtp:media-clock-us:1";
const MAX_CAPTURE_US: u64 = (1 << 38) - 1;

struct CaptureTime(u64);

impl MarshalSize for CaptureTime {
    fn marshal_size(&self) -> usize {
        size_of::<u64>()
    }
}

impl Marshal for CaptureTime {
    fn marshal_to(&self, destination: &mut [u8]) -> Result<usize> {
        let destination = destination
            .get_mut(..self.marshal_size())
            .ok_or(Error::ErrBufferShort)?;
        destination.copy_from_slice(&self.0.to_be_bytes());
        Ok(destination.len())
    }
}

pub(super) fn extension(capture_us: u64) -> Option<HeaderExtension> {
    (capture_us <= MAX_CAPTURE_US).then(|| HeaderExtension::Custom {
        uri: URI.into(),
        extension: Box::new(CaptureTime(capture_us)),
    })
}

pub(super) fn extension_id(parameters: &RTCRtpParameters) -> Option<u8> {
    parameters
        .header_extensions
        .iter()
        .find(|extension| extension.uri == URI)
        .and_then(|extension| u8::try_from(extension.id).ok())
        .filter(|id| *id != 0)
}

pub(super) fn capture_us(header: &Header, id: Option<u8>) -> Option<u64> {
    let bytes = header.get_extension(id?)?;
    let timestamp = u64::from_be_bytes(bytes.as_ref().try_into().ok()?);
    (timestamp <= MAX_CAPTURE_US).then_some(timestamp)
}
