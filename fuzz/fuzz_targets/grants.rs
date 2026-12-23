#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| kunai_fuzz::grants(data));
