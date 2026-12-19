pub trait Random {
    fn below(&mut self, n: usize) -> usize;
}

pub struct Rng(pub u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        assert_ne!(
            seed, 0,
            "Rng seed must be non-zero: xorshift64(0) is stuck at 0"
        );
        Self(seed)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> u64 {
        assert_ne!(
            self.0, 0,
            "Rng seed must be non-zero: xorshift64(0) is stuck at 0"
        );
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    pub fn chance(&mut self, pct: usize) -> bool {
        self.below(100) < pct
    }

    pub fn pick<'a, T: ?Sized>(&mut self, xs: &[&'a T]) -> &'a T {
        xs[self.below(xs.len())]
    }
}

impl Random for Rng {
    fn below(&mut self, n: usize) -> usize {
        Rng::below(self, n)
    }
}

pub struct StarRng(pub u64);

impl StarRng {
    pub fn new(seed: u64) -> Self {
        assert_ne!(seed, 0, "StarRng seed must be non-zero");
        Self(seed)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> u64 {
        assert_ne!(self.0, 0, "StarRng seed must be non-zero");
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

impl Random for StarRng {
    fn below(&mut self, n: usize) -> usize {
        StarRng::below(self, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::catch;

    #[test]
    fn constructors_refuse_zero_seeds() {
        assert!(catch(|| Rng::new(0)).is_err());
        assert!(catch(|| StarRng::new(0)).is_err());

        let mut r = Rng::new(1);
        assert_ne!(r.next(), 0);
        let mut s = StarRng::new(1);
        assert_ne!(s.next(), 0);
    }

    #[test]
    fn tuple_zero_seeds_panic_when_used() {
        assert!(
            catch(|| {
                let mut r = Rng(0);
                r.next();
            })
            .is_err()
        );
        assert!(
            catch(|| {
                let mut r = StarRng(0);
                r.next();
            })
            .is_err()
        );
        assert!(
            catch(|| {
                let mut r = Rng(0);
                r.below(7);
            })
            .is_err()
        );
    }

    #[test]
    fn below_and_chance_stay_in_range() {
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        for n in [1usize, 2, 3, 10, 100] {
            assert!(r.below(n) < n);
        }
        assert!(r.below(0) < 1);
        let mut s = StarRng(0x9E37_79B9_7F4A_7C15);
        for n in [1usize, 2, 3, 10, 100] {
            assert!(s.below(n) < n);
        }
        let values = [1usize, 2, 3];
        let refs: Vec<&usize> = values.iter().collect();
        let picked = *r.pick(&refs);
        assert!(values.contains(&picked));
        let _ = r.chance(50);
    }
}
