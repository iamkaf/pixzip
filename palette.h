/* Palette choices for the PNG tool. The library always codes the caller's
   indices as given. */
#ifndef PIXZIP_PALETTE_H
#define PIXZIP_PALETTE_H

#include <stdint.h>
#include <stdlib.h>

struct picture {
    uint32_t w, h, k, alphas;
    uint8_t *px;
    uint8_t rgb[768], alpha[256];
};

struct literal {
    uint8_t north, colour;
};

/* Bound the search on large pictures. The final size comparison always
   uses every pixel. */
#define SAMPLE 16384

static uint32_t literals(const struct picture *p, int rev, struct literal *out)
{
    uint32_t i, n = p->w * p->h, count = 0;
    int dx = rev ? -1 : 1, dy = dx * (int)p->w;

    /* Renumbering leaves all neighbour comparisons alone except at the
       first pixel, where the missing neighbours have index zero. */
    for (i = 1; i < n && count < SAMPLE; i++) {
        const uint8_t *v = p->px + (rev ? n - 1 - i : i);
        uint32_t x = i % p->w;
        uint8_t west = x ? v[-dx] : v[-dy];
        uint8_t north = i >= p->w ? v[-dy] : west;
        uint8_t ne = i >= p->w && x + 1 < p->w ? v[dx - dy] : north;

        if (*v != west && *v != north && *v != ne) {
            out[count].north = north;
            out[count++].colour = *v;
        }
    }
    return count;
}

static void exchange(uint8_t *a, uint8_t *b, uint32_t length)
{
    while (length--) {
        uint8_t v = *a;
        *a++ = *b;
        *b++ = v;
    }
}

/* Literal trees adapt by 1/16. Count pairs seen within 16 literals of
   each other in the same tree, so they can share the high index bits. */
static void cluster(const struct literal *lit, uint32_t count, uint8_t *order, uint32_t k)
{
    uint32_t (*weight)[256] = calloc(k, sizeof *weight);
    uint32_t degree[256] = { 0 }, seen[256] = { 0 };
    uint8_t recent[256][16];
    uint32_t i, j, a, b, width, at;

    if (!weight)
        return;
    for (i = 0; i < count; i++) {
        uint32_t c = lit[i].north, v = lit[i].colour;

        for (j = 0; j < seen[c] && j < 16; j++) {
            uint32_t u = recent[c][j];

            if (v != u) {
                weight[u][v]++;
                weight[v][u]++;
                degree[u]++;
                degree[v]++;
            }
        }
        recent[c][seen[c]++ % 16] = (uint8_t)v;
    }
    /* Pair colours, then pairs, and so on. Prefer the strongest link
       relative to both groups' total links, so rare colours get a turn.
       The first colour of each group stands for it at the next level. */
    for (width = 1; width < k; width *= 2)
        for (at = 0; at + 2 * width <= k; at += 2 * width) {
            uint32_t best = 0, scale = 1, left = at, right = at + width;

            for (i = at; i + 2 * width <= k; i += width)
                for (j = i + width; j + width <= k; j += width) {
                    uint32_t u = order[i], v = order[j], total = degree[u] + degree[v] + 2;

                    if ((uint64_t)weight[u][v] * scale > (uint64_t)best * total) {
                        best = weight[u][v];
                        scale = total;
                        left = i;
                        right = j;
                    }
                }
            exchange(order + at, order + left, width);
            exchange(order + at + width, order + right, width);
            a = order[at];
            b = order[at + width];
            degree[a] = degree[a] + degree[b] - 2 * weight[a][b];
            for (j = 0; j < k; j++) {
                weight[a][j] += weight[b][j];
                weight[j][a] = weight[a][j];
            }
        }
    free(weight);
}

static int palette_order(const struct picture *p, int rev, uint8_t *map)
{
    struct literal lit[SAMPLE];
    uint32_t count = literals(p, rev, lit), i, n = 0, mask = 0;
    uint8_t order[256], seen[256] = { 0 };

    /* Break ties by first appearance, independent of the input numbering. */
    for (i = 0; i < count; i++) {
        uint8_t v = lit[i].colour;

        if (!seen[v]) {
            order[n++] = v;
            seen[v] = 1;
        }
    }
    for (i = 0; i < p->w * p->h && n < p->k; i++) {
        uint8_t v = p->px[i];

        if (!seen[v]) {
            order[n++] = v;
            seen[v] = 1;
        }
    }
    if (n < p->k)    /* Keep sparse indexed palettes intact. */
        return 0;
    cluster(lit, count, order, n);
    /* A single clear colour costs just one alpha byte at index zero.
       XOR swaps whole branches where the index tree is full. */
    for (i = 0; i < n; i++)
        if (p->alpha[order[i]] != 255) {
            mask = i;
            break;
        }
    for (i = 0; i < n; i++)
        map[order[i]] = (uint8_t)((i ^ mask) < n ? i ^ mask : i);
    return 1;
}

#endif
