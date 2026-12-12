/* Keep LodePNG's state and allocator on the C side of the boundary.
   Return packed indices for indexed PNGs and RGBA for everything else. */
#include <stdlib.h>
#include <string.h>
#include "../lodepng/lodepng.h"

const char *read_png(const unsigned char *data, size_t len, unsigned char **raw,
                     unsigned *w, unsigned *h, unsigned *bits, unsigned char *palette,
                     size_t *colours)
{
    LodePNGState st;
    unsigned e;

    lodepng_state_init(&st);
    e = lodepng_inspect(w, h, &st, data, len);
    if (!e && (*w > 65535 || *h > 65535)) {
        lodepng_state_cleanup(&st);
        return "is wider or taller than 65535 pixels";
    }
    if (!e) {
        *bits = st.info_png.color.bitdepth;
        if (st.info_png.color.colortype == LCT_PALETTE) {
            st.decoder.color_convert = 0;
            e = lodepng_decode(raw, w, h, &st, data, len);
            if (!e) {
                *colours = st.info_png.color.palettesize;
                memcpy(palette, st.info_png.color.palette, *colours * 4);
            }
        } else {
            *bits = *bits == 16 ? 16 : 8;
            e = lodepng_decode_memory(raw, w, h, data, len, LCT_RGBA, *bits);
        }
    }
    lodepng_state_cleanup(&st);
    if (e) {
        free(*raw);
        return lodepng_error_text(e);
    }
    return NULL;
}

void free_png(unsigned char *raw)
{
    free(raw);
}
