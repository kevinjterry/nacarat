# Nacarat

An experimental pixel-art point-and-shoot camera, built on the RISC-V ESP32-P4 in Rust. 

- A live, processed viewfinder on its touchscreen
- Saves photos as PNGs to a microSD card.
- Each photo is downsampled, color-graded, and quantized to a small palette with
  choice of various dithering.
- More to come

## Hardware

- Waveshare ESP32-P4 3.5" Smart Vision Touch board, with the OV5647 camera for prototyping
- Custom PCBA with interchangeable 12mm lens options is in progress

## Building

You need [Rust](https://rustup.rs/), plus:

```sh
cargo install ldproxy espflash
```

The pinned nightly toolchain installs itself, and the first build downloads ESP-IDF, so it
takes a while. To build, flash, and open the serial monitor:

```sh
cargo run --release
```

If more than one board is connected, set `ESPFLASH_PORT` to the camera's serial port.

## Palettes

Nacarat has a set of built-in palettes. To add more, put palette files (`.hex`, `.gpl`, or
`.txt`, as exported by [Lospec](https://lospec.com/palette-list)) in `NACARAT/PALETTES` on the
SD card.

## Desktop preview

The image pipeline is a separate crate that also runs on your computer. This renders every preset
profile on a photo, plus a contact sheet of every dither method and palette:

```sh
cargo run -p nacarat-pipeline --example process --target aarch64-apple-darwin -- photo.jpg out/
```

Use your own machine's target triple if you're not on an Apple Silicon Mac.

## License

[MIT](LICENSE)
