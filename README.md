# Nacarat

An experimental pixel-art point-and-shoot camera, built on the RISC-V ESP32-P4 in Rust. 

- A live, processed viewfinder on its touchscreen
- Saves photos as PNGs to a microSD card.
- Each photo is downsampled, colour-graded, and quantized to a small palette with
  your choice of dithering (Bayer, Floyd–Steinberg, Atkinson, Sierra, or pattern dithering).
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
SD card. A few to try are in [`palettes/`](palettes/):
[Curiosities](https://lospec.com/palette-list/curiosities),
[Lost Century](https://lospec.com/palette-list/lost-century),
[Oil 6](https://lospec.com/palette-list/oil-6), and
[SLSO8](https://lospec.com/palette-list/slso8), all from Lospec.

## Desktop preview

The image pipeline is a separate crate that also runs on your computer. This renders every preset
profile on a photo, plus a contact sheet of every dither method and palette:

```sh
cargo run -p nacarat-pipeline --example process --target aarch64-apple-darwin -- photo.jpg out/
```

Use your own machine's target triple if you're not on an Apple Silicon Mac.

## License

[MIT](LICENSE)
