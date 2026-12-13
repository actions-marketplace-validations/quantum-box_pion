pub fn tools() {}

#[derive(Debug)]
pub struct Size(pub u32);

macro_rules! equality {
    () => {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    };
}

impl PartialEq for Size {
    equality!();
}
