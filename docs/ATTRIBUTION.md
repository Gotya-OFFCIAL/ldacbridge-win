# Public build attribution

## libldac (AOSP)

- Path: `third_party/libldac`
- Copyright (C) 2013-2016 Sony Corporation
- License: Apache License 2.0 (`third_party/libldac/LICENSE`, `NOTICE`)

## Fraunhofer FDK AAC

- Path: `third_party/fdk-aac`
- License: Fraunhofer FDK AAC Codec Library for Android License (see
  `third_party/fdk-aac/NOTICE`); redistribution allowed with the license and
  notice, no patent license is granted.

## SBC encoder

- Path: `crates/codec/src/sbc`
- Derived from the Bluedroid SBC implementation, Apache-2.0; Rust port from
  the BlueCaster reference implementation.

## BlueCaster

- https://github.com/SeiyaFunaokaJP/BlueCaster
- Apache-2.0 OR MIT (source). Used as architecture and FFI reference; this
  project does not link BTstack.

## Not included in the public build

- libopenaptx (LGPL-2.1-or-later)
- LHDC V5 encoder
- aptX Adaptive encoder
- BTstack
