## Rough Overview

Nacarat is a goofy name for an experimental p&s camera.

1. Using cheap 5mp OV5647 sensor
2. 12mm threaded lenses
3. Image processing pipeline for dithering, colorgrading, etc.
4. Viewfinder on small IPS display (consider simple look-through?)

The intent is an interesting pocket camera based on the ESP32-P4 and Rust.

## Hardware

ESP32-P4 based. MVP hardware is the Waveshare ESP32-P4 3.5" Smart Vision Touch with OV5647 and 3.5" 480x320 touchscreen.

## UI

Initial MVP concept is continous viewfinder. Reduced resolution for a reasonable framerate. Settings via touchscreen menu.

## Profiles

Profiles change the appearance of a photograph through parameters. For example:

- Aspect ratio and resolution
- Downsampling method
- Color grading and adjustments
- Brightness, contrast, saturation
- Quantization
- Dithering type and style

Create, edit, duplicate, rename, and save custom profiles in the future.

## Image Processing

Modular pipeline for adding, swapping, etc.

Sensor → Crop(?) → Downsample → Color adjustments → Quantization / dithering → Save output

## Subsystems

| Subsystem  | Responsibility                 |
| ---------- | ------------------------------ |
| Camera     | Sensor configuration and frame |
| Processing | Transformations and effects    |
| Profiles   | Profile selection and config   |
| Viewfinder | Live preview and display after |
| UI         | Touch, shutter, and navigation |
| Storage    | Encoding and microSD access    |
| Settings   | Global configuration           |

## Future Considerations

- User created and editable profiles
- Additional image-processing algorithms (download from repo?)
- Experimental lenses
- Wireless image transfer
