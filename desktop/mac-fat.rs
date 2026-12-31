// Preserve the original Mach-O slices (including the arm64 linker signature).
use std::{env, fs};
fn main() {
    let mut args = env::args().skip(1);
    let mut result = vec![0u8; 48];
    result[..8].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2]);
    for (idx, cpu) in [0x01000007u32, 0x0100000c].iter().enumerate() {
        let bytes = fs::read(args.next().unwrap()).unwrap();
        let field = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        assert_eq!(field(0), 0xfeedfacf);
        assert_eq!(field(4), *cpu);
        let base = result.len().next_multiple_of(16384);
        for (n, v) in [*cpu, field(8), base as u32, bytes.len() as u32, 14]
            .iter()
            .enumerate()
        {
            let p = 8 + 20 * idx + 4 * n;
            result[p..p + 4].copy_from_slice(&v.to_be_bytes());
        }
        result.resize(base, 0);
        result.extend_from_slice(&bytes);
    }
    fs::write(args.next().unwrap(), result).unwrap();
}
