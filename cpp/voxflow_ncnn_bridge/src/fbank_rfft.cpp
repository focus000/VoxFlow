#include "kaldi-native-fbank/csrc/rfft.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <stdexcept>
#include <vector>

namespace knf {

namespace {

constexpr double kTwoPi = 6.283185307179586476925286766559;

bool is_power_of_two(int32_t n) noexcept {
    return n > 0 && (n & (n - 1)) == 0;
}

}

class Rfft::RfftImpl {
public:
    RfftImpl(int32_t n, bool inverse)
        : n_(n),
          half_n_(n / 2),
          inverse_(inverse),
          pow2_half_(is_power_of_two(n / 2)) {
        if (n < 2 || (n & 1) != 0) {
            throw std::invalid_argument("Rfft length n must be an even integer >= 2");
        }

        if (pow2_half_ && half_n_ >= 1) {
            bitrev_.resize(static_cast<size_t>(half_n_), 0);
            int32_t bits = 0;
            while ((1 << bits) < half_n_) {
                ++bits;
            }
            for (int32_t i = 0; i < half_n_; ++i) {
                int32_t rev = 0;
                for (int32_t b = 0; b < bits; ++b) {
                    if ((i >> b) & 1) {
                        rev |= (1 << (bits - 1 - b));
                    }
                }
                bitrev_[static_cast<size_t>(i)] = rev;
            }

            half_cos_.resize(static_cast<size_t>(half_n_));
            half_sin_.resize(static_cast<size_t>(half_n_));
            for (int32_t k = 0; k < half_n_; ++k) {
                double angle = -kTwoPi * static_cast<double>(k) / static_cast<double>(half_n_);
                half_cos_[static_cast<size_t>(k)] = static_cast<float>(std::cos(angle));
                half_sin_[static_cast<size_t>(k)] = static_cast<float>(std::sin(angle));
            }
        }

        full_cos_.resize(static_cast<size_t>(half_n_));
        full_sin_.resize(static_cast<size_t>(half_n_));
        for (int32_t k = 0; k < half_n_; ++k) {
            double angle = -kTwoPi * static_cast<double>(k) / static_cast<double>(n_);
            full_cos_[static_cast<size_t>(k)] = static_cast<float>(std::cos(angle));
            full_sin_[static_cast<size_t>(k)] = static_cast<float>(std::sin(angle));
        }
    }

    void Compute(float* in_out) const {
        if (!inverse_) {
            forward(in_out);
        } else {
            reverse(in_out);
        }
    }

    void Compute(double* in_out) const {
        std::vector<float> tmp(in_out, in_out + n_);
        Compute(tmp.data());
        std::copy(tmp.begin(), tmp.end(), in_out);
    }

private:
    void complex_fft_half_ptr(float* zr, float* zi, bool inv) const {
        const int32_t m = half_n_;
        if (m == 1) {
            return;
        }
        for (int32_t i = 0; i < m; ++i) {
            int32_t j = bitrev_[static_cast<size_t>(i)];
            if (i < j) {
                std::swap(zr[i], zr[j]);
                std::swap(zi[i], zi[j]);
            }
        }

        const float sign = inv ? -1.0f : 1.0f;
        for (int32_t len = 2; len <= m; len <<= 1) {
            const int32_t half_len = len >> 1;
            const int32_t step = m / len;
            for (int32_t i = 0; i < m; i += len) {
                for (int32_t j = 0; j < half_len; ++j) {
                    const size_t tw_idx = static_cast<size_t>(j * step);
                    const float wr = half_cos_[tw_idx];
                    const float wi = sign * half_sin_[tw_idx];

                    const int32_t u = i + j;
                    const int32_t v = i + j + half_len;

                    const float tr = wr * zr[v] - wi * zi[v];
                    const float ti = wr * zi[v] + wi * zr[v];

                    zr[v] = zr[u] - tr;
                    zi[v] = zi[u] - ti;
                    zr[u] += tr;
                    zi[u] += ti;
                }
            }
        }
    }

    void complex_fft_half(std::vector<float>& zr, std::vector<float>& zi, bool inv) const {
        complex_fft_half_ptr(zr.data(), zi.data(), inv);
    }

    void forward(float* in_out) const {
        if (!pow2_half_) {
            std::vector<float> out(static_cast<size_t>(n_), 0.0f);
            for (int32_t k = 0; k <= half_n_; ++k) {
                double sum_r = 0.0;
                double sum_i = 0.0;
                for (int32_t j = 0; j < n_; ++j) {
                    double angle = -kTwoPi * static_cast<double>(j) * static_cast<double>(k) /
                                   static_cast<double>(n_);
                    sum_r += static_cast<double>(in_out[j]) * std::cos(angle);
                    sum_i += static_cast<double>(in_out[j]) * std::sin(angle);
                }
                if (k == 0) {
                    out[0] = static_cast<float>(sum_r);
                } else if (k == half_n_) {
                    out[1] = static_cast<float>(sum_r);
                } else {
                    out[static_cast<size_t>(2 * k)] = static_cast<float>(sum_r);
                    out[static_cast<size_t>(2 * k + 1)] = static_cast<float>(sum_i);
                }
            }
            std::copy(out.begin(), out.end(), in_out);
            return;
        }

        float stack_zr[512];
        float stack_zi[512];
        std::vector<float> heap_zr;
        std::vector<float> heap_zi;
        float* zr = stack_zr;
        float* zi = stack_zi;
        if (half_n_ > 512) {
            heap_zr.resize(static_cast<size_t>(half_n_));
            heap_zi.resize(static_cast<size_t>(half_n_));
            zr = heap_zr.data();
            zi = heap_zi.data();
        }
        for (int32_t j = 0; j < half_n_; ++j) {
            zr[j] = in_out[2 * j];
            zi[j] = in_out[2 * j + 1];
        }

        complex_fft_half_ptr(zr, zi, false);

        const float z0r = zr[0];
        const float z0i = zi[0];
        in_out[0] = z0r + z0i;
        in_out[1] = z0r - z0i;

        for (int32_t k = 1; k < half_n_; ++k) {
            const size_t idx = static_cast<size_t>(k);
            const size_t sym = static_cast<size_t>(half_n_ - k);

            const float zkr = zr[idx];
            const float zki = zi[idx];
            const float zsr = zr[sym];
            const float zsi = -zi[sym];

            const float er = 0.5f * (zkr + zsr);
            const float ei = 0.5f * (zki + zsi);

            const float or_val = 0.5f * (zki - zsi);
            const float oi_val = -0.5f * (zkr - zsr);

            const float wr = full_cos_[idx];
            const float wi = full_sin_[idx];

            const float wor = wr * or_val - wi * oi_val;
            const float woi = wr * oi_val + wi * or_val;

            in_out[2 * k] = er + wor;
            in_out[2 * k + 1] = ei + woi;
        }
    }

    void reverse(float* in_out) const {
        std::vector<float> xr(static_cast<size_t>(half_n_ + 1), 0.0f);
        std::vector<float> xi(static_cast<size_t>(half_n_ + 1), 0.0f);
        xr[0] = in_out[0];
        xr[static_cast<size_t>(half_n_)] = in_out[1];
        for (int32_t k = 1; k < half_n_; ++k) {
            xr[static_cast<size_t>(k)] = in_out[2 * k];
            xi[static_cast<size_t>(k)] = in_out[2 * k + 1];
        }

        if (!pow2_half_) {
            std::vector<float> out(static_cast<size_t>(n_), 0.0f);
            for (int32_t j = 0; j < n_; ++j) {
                double sum = static_cast<double>(xr[0]) +
                             static_cast<double>(xr[static_cast<size_t>(half_n_)]) *
                                 ((j & 1) ? -1.0 : 1.0);
                for (int32_t k = 1; k < half_n_; ++k) {
                    double angle = kTwoPi * static_cast<double>(j) * static_cast<double>(k) /
                                   static_cast<double>(n_);
                    sum += 2.0 * (static_cast<double>(xr[static_cast<size_t>(k)]) * std::cos(angle) -
                                  static_cast<double>(xi[static_cast<size_t>(k)]) * std::sin(angle));
                }
                out[static_cast<size_t>(j)] = static_cast<float>(sum);
            }
            std::copy(out.begin(), out.end(), in_out);
            return;
        }

        std::vector<float> zr(static_cast<size_t>(half_n_));
        std::vector<float> zi(static_cast<size_t>(half_n_));
        zr[0] = xr[0] + xr[static_cast<size_t>(half_n_)];
        zi[0] = xr[0] - xr[static_cast<size_t>(half_n_)];

        for (int32_t k = 1; k < half_n_; ++k) {
            const size_t idx = static_cast<size_t>(k);
            const size_t sym = static_cast<size_t>(half_n_ - k);

            const float er = xr[idx] + xr[sym];
            const float ei = xi[idx] - xi[sym];

            const float dr = xr[idx] - xr[sym];
            const float di = xi[idx] + xi[sym];

            const float wr = full_cos_[idx];
            const float wi = -full_sin_[idx];

            const float or_val = -(dr * wi + di * wr);
            const float oi_val = (dr * wr - di * wi);

            zr[idx] = er - oi_val;
            zi[idx] = ei + or_val;
        }

        complex_fft_half(zr, zi, true);

        for (int32_t j = 0; j < half_n_; ++j) {
            in_out[2 * j] = zr[static_cast<size_t>(j)];
            in_out[2 * j + 1] = zi[static_cast<size_t>(j)];
        }
    }

    int32_t n_;
    int32_t half_n_;
    bool inverse_;
    bool pow2_half_;
    std::vector<int32_t> bitrev_;
    std::vector<float> half_cos_;
    std::vector<float> half_sin_;
    std::vector<float> full_cos_;
    std::vector<float> full_sin_;
};

Rfft::Rfft(int32_t n, bool inverse)
    : impl_(std::make_unique<RfftImpl>(n, inverse)) {}

Rfft::~Rfft() = default;

void Rfft::Compute(float* in_out) {
    impl_->Compute(in_out);
}

void Rfft::Compute(double* in_out) {
    impl_->Compute(in_out);
}

}
