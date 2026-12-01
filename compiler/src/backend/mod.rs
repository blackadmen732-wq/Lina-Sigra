// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Backends. `llvm` turns Sigra IR into LLVM IR; `toolchain` drives clang to produce a native
//! executable and caches the compiled runtime.

pub mod llvm;
pub mod toolchain;
