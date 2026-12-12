/* Palette choices for the PNG tool. The library always codes the caller's
   indices as given. */
#ifndef PIXZIP_PALETTE_H
#define PIXZIP_PALETTE_H

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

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

/* -log2(q / 2048) in 4096ths of a bit. Normalize, then get the
   fractional bits by repeated squaring, without a math library. */
static uint16_t price(uint32_t q)
{
    uint32_t cost = 0, bit;

    while (q < 2048) {
        q *= 2;
        cost += 4096;
    }
    q <<= 4;    /* 1 <= q / 32768 < 2 */
    for (bit = 2048; bit; bit >>= 1) {
        q = q * q >> 15;
        if (q >= 65536) {
            q >>= 1;
            cost -= bit;
        }
    }
    return (uint16_t)cost;
}

struct transition {
    uint16_t cost, next;
};

struct context {
    uint8_t used[256];
    uint32_t start, end;
};

struct model {
    struct transition step[4096];
    struct context ctx[256];
    uint8_t values[SAMPLE];
    uint32_t base;
};

/* Group the literals by north colour, keeping each tree's coding order.
   Tabulate both outcomes of the range coder's probability update. */
static void prepare(struct model *m, const struct literal *lit, uint32_t count, uint32_t k)
{
    uint32_t i, c, at;

    for (i = 1; i < 2048; i++) {
        m->step[2 * i].cost = price(i);
        m->step[2 * i].next = (uint16_t)(i + ((2048 - i) >> 4));
        m->step[2 * i + 1].cost = price(2048 - i);
        m->step[2 * i + 1].next = (uint16_t)(i - (i >> 4));
    }
    m->base = 1;
    while (m->base < k)
        m->base *= 2;
    for (i = 0; i < count; i++)
        m->ctx[lit[i].north].end++;
    for (c = 0, at = 0; c < k; c++) {
        m->ctx[c].start = at;
        at += m->ctx[c].end;
        m->ctx[c].end = m->ctx[c].start;
    }
    for (i = 0; i < count; i++) {
        struct context *tree = m->ctx + lit[i].north;

        m->values[tree->end++] = lit[i].colour;
        tree->used[lit[i].colour] = 1;
    }
}

/* The nodes along a path are independent, so we can visit them from
   leaf to root. Even SAMPLE * 8 bits at the lowest probability (15/2048)
   cost less than 2^32 units. */
static uint32_t tree_cost(const struct model *m, const struct context *tree, const uint8_t *map)
{
    uint16_t prob[256];
    uint32_t i, v, sum = 0;

    for (i = 1; i < m->base; i++)
        prob[i] = 1024;
    for (i = tree->start; i < tree->end; i++)
        for (v = m->base + map[m->values[i]]; v > 1; v >>= 1) {
            struct transition t = m->step[2 * prob[v >> 1] + (v & 1)];

            sum += t.cost;
            prob[v >> 1] = t.next;
        }
    return sum;
}

static uint32_t alpha_cost(const struct picture *p, const uint8_t *map)
{
    uint32_t i, n = 0;

    for (i = 0; i < p->alphas; i++)
        if (p->alpha[i] != 255 && map[i] >= n)
            n = map[i] + 1;
    return n * 8 * 4096;
}

struct search {
    struct model model;
    uint8_t order[256];    /* index to colour, the inverse of map */
    uint32_t cost[256];
    uint64_t total;
};

/* A swap affects only trees that have seen one of its colours. */
static void try_swap(const struct picture *p, struct search *s, uint32_t i, uint32_t j, uint32_t width,
                     uint32_t slack)
{
    uint8_t map[256];
    uint32_t t, c, trial[256];
    uint64_t sum;

    exchange(s->order + i, s->order + j, width);
    for (t = 0; t < p->k; t++)
        map[s->order[t]] = (uint8_t)t;
    sum = alpha_cost(p, map);
    for (c = 0; c < p->k; c++) {
        const struct context *tree = s->model.ctx + c;

        trial[c] = s->cost[c];
        for (t = 0; t < width; t++)
            if (tree->used[s->order[i + t]] || tree->used[s->order[j + t]]) {
                trial[c] = tree_cost(&s->model, tree, map);
                break;
            }
        sum += trial[c];
    }
    if (sum < s->total + slack) {
        s->total = sum;
        memcpy(s->cost, trial, p->k * sizeof *trial);
    } else
        exchange(s->order + i, s->order + j, width);
}

static void refine(const struct picture *p, const struct literal *lit, uint32_t count, uint8_t *map)
{
    struct search s = { 0 };
    uint32_t k = p->k, pass, width, i, j;
    uint64_t best;

    prepare(&s.model, lit, count, k);
    s.total = alpha_cost(p, map);
    for (i = 0; i < k; i++) {
        s.order[map[i]] = (uint8_t)i;
        s.cost[i] = tree_cost(&s.model, s.model.ctx + i, map);
        s.total += s.cost[i];
    }
    best = s.total;
    /* Allow a move costing less than four bits, then one, then none.
       This can break up a poor pairing before a better one is found. */
    for (pass = 0; pass < 4; pass++) {
        uint32_t slack = pass == 0 ? 4 * 4096 : pass == 1 ? 4096 : 0;
        uint64_t before = s.total;

        for (width = 1; 2 * width <= k; width *= 2)
            for (i = 0; i + 2 * width <= k; i += width)
                for (j = i + width; j + width <= k; j += width)
                    if ((i ^ j) != width)    /* Swapping siblings just inverts a bit. */
                        try_swap(p, &s, i, j, width, slack);
        if (s.total < best) {
            best = s.total;
            for (i = 0; i < k; i++)
                map[s.order[i]] = (uint8_t)i;
        }
        if (!slack && s.total == before)
            break;
    }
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
    refine(p, lit, count, map);
    /* With no alpha table, give zero to the first pixel if we can do
       it by mirroring complete branches. This saves its literal. */
    if (!p->alphas) {
        uint32_t width = 1;

        mask = map[p->px[rev ? p->w * p->h - 1 : 0]];
        while (width <= mask)
            width *= 2;
        if (width <= n)
            for (i = 0; i < n; i++)
                if (map[i] < width)
                    map[i] ^= mask;
    }
    return 1;
}

#endif
