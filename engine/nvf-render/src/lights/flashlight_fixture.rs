/// The flashlight's reach, brightness and colour (`flashlight.rs` `RANGE`, `BRIGHTNESS`,
/// `COLOUR_RGB`, which its tests hold to these; this file is also compiled alone, by
/// nvf-shader-tests, so it names no other module).
pub const RANGE: f32 = 2800.0;
pub const BRIGHTNESS: f32 = 2.0;
pub const COLOUR_RGB: [u8; 3] = [255, 242, 219];
