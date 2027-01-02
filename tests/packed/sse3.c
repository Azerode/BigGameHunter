/* Instructions that compilers use when the processor can be a little newer. */
#include <pmmintrin.h>
#include <stdio.h>

#define APART __attribute__((noinline))

APART void turned(const double *a, const double *b, double *to) { _mm_storeu_pd(to, _mm_addsub_pd(_mm_loadu_pd(a), _mm_loadu_pd(b))); }
APART void sums(const double *a, const double *b, double *to) { _mm_storeu_pd(to, _mm_hadd_pd(_mm_loadu_pd(a), _mm_loadu_pd(b))); }
APART void differences(const double *a, const double *b, double *to) { _mm_storeu_pd(to, _mm_hsub_pd(_mm_loadu_pd(a), _mm_loadu_pd(b))); }
APART void twice(const double *a, double *to) { _mm_storeu_pd(to, _mm_loaddup_pd(a)); }

APART void small_turned(const float *a, const float *b, float *to) { _mm_storeu_ps(to, _mm_addsub_ps(_mm_loadu_ps(a), _mm_loadu_ps(b))); }
APART void small_sums(const float *a, const float *b, float *to) { _mm_storeu_ps(to, _mm_hadd_ps(_mm_loadu_ps(a), _mm_loadu_ps(b))); }
APART void small_differences(const float *a, const float *b, float *to) { _mm_storeu_ps(to, _mm_hsub_ps(_mm_loadu_ps(a), _mm_loadu_ps(b))); }
APART void even(const float *a, float *to) { _mm_storeu_ps(to, _mm_moveldup_ps(_mm_loadu_ps(a))); }
APART void odd(const float *a, float *to) { _mm_storeu_ps(to, _mm_movehdup_ps(_mm_loadu_ps(a))); }

APART void letters(const char *a, char *to) { _mm_storeu_si128((__m128i *)to, _mm_lddqu_si128((const __m128i *)a)); }

double wide[5] = {3, 5, 10, 20, 7};
float small[8] = {1, 2, 5, 10, 17, 26, 37, 50};
double out[2];
float small_out[4];
char copy[17];

APART void show(const char *name) { printf("%s %g %g\n", name, out[0], out[1]); }
APART void show_small(const char *name) { printf("%s %g %g %g %g\n", name, small_out[0], small_out[1], small_out[2], small_out[3]); }

int main(void) {
    turned(wide, wide + 2, out);
    show("turned");
    sums(wide, wide + 2, out);
    show("sums");
    differences(wide, wide + 2, out);
    show("differences");
    twice(wide + 4, out);
    show("twice");
    small_turned(small, small + 4, small_out);
    show_small("small turned");
    small_sums(small, small + 4, small_out);
    show_small("small sums");
    small_differences(small, small + 4, small_out);
    show_small("small differences");
    even(small, small_out);
    show_small("even");
    odd(small, small_out);
    show_small("odd");
    letters("the letters of a text", copy);
    printf("%s\n", copy);
    return 0;
}
