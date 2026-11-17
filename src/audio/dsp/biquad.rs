#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Coefficients {
    pub b: [f64; 3],
    pub a: [f64; 2],
}

impl Coefficients {
    pub const IDENTITY: Self = Self {
        b: [1.0, 0.0, 0.0],
        a: [0.0, 0.0],
    };

    pub fn peaking(rate: f64, frequency: f64, gain_db: f64) -> Self {
        if gain_db == 0.0 || frequency >= rate * 0.5 {
            return Self::IDENTITY;
        }
        // RBJ peaking EQ, Q = 1.1; all coefficients normalized by a0.
        let amplitude = 10.0_f64.powf(gain_db / 40.0);
        let omega = std::f64::consts::TAU * frequency / rate;
        let alpha = omega.sin() / (2.0 * 1.1);
        let cosine = omega.cos();
        let a0 = 1.0 + alpha / amplitude;
        Self {
            b: [
                (1.0 + alpha * amplitude) / a0,
                -2.0 * cosine / a0,
                (1.0 - alpha * amplitude) / a0,
            ],
            a: [-2.0 * cosine / a0, (1.0 - alpha / amplitude) / a0],
        }
    }
}

#[derive(Clone, Copy, Default)]
struct History {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

#[derive(Clone, Copy)]
pub(super) struct Biquad {
    coefficients: Coefficients,
    target: Coefficients,
    delta: Coefficients,
    remaining: u8,
    histories: [History; 2],
}

impl Biquad {
    pub fn new(coefficients: Coefficients) -> Self {
        Self {
            coefficients,
            target: coefficients,
            delta: Coefficients {
                b: [0.0; 3],
                a: [0.0; 2],
            },
            remaining: 0,
            histories: [History::default(); 2],
        }
    }

    pub fn target(&mut self, coefficients: Coefficients) {
        self.target = coefficients;
        self.remaining = 32;
        for i in 0..3 {
            self.delta.b[i] = (coefficients.b[i] - self.coefficients.b[i]) / 32.0;
        }
        for i in 0..2 {
            self.delta.a[i] = (coefficients.a[i] - self.coefficients.a[i]) / 32.0;
        }
    }

    pub fn advance(&mut self) {
        if self.remaining == 0 {
            return;
        }
        self.remaining -= 1;
        if self.remaining == 0 {
            self.coefficients = self.target;
        } else {
            for i in 0..3 {
                self.coefficients.b[i] += self.delta.b[i];
            }
            for i in 0..2 {
                self.coefficients.a[i] += self.delta.a[i];
            }
        }
    }

    pub fn sample(&mut self, channel: usize, input: f64) -> f64 {
        let state = &mut self.histories[channel];
        let c = self.coefficients;
        // Direct form I retains actual input/output history when coefficients change.
        let output = c.b[0] * input + c.b[1] * state.x1 + c.b[2] * state.x2
            - c.a[0] * state.y1
            - c.a[1] * state.y2;
        state.x2 = state.x1;
        state.x1 = input;
        state.y2 = state.y1;
        state.y1 = if output.abs() < 1e-30 { 0.0 } else { output };
        output
    }

    pub fn clear(&mut self) {
        self.histories = [History::default(); 2];
    }
}
