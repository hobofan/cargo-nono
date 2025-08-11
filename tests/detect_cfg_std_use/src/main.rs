#![no_std]

// This use statement should be ignored by use_has_std because it has cfg(feature = "std")
#[cfg(feature = "std")]
use std::collections::HashMap;

// This use statement should be ignored
#[cfg(all(feature = "std"))]
use std::ops::Add;

fn main() {
    #[cfg(feature = "std")]
    {
        let _map: HashMap<i32, i32> = HashMap::new();
    }
}

