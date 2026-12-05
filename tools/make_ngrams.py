"""Builds the letter-trigram tables of the automatic switch (src/lang.rs).

For each language a table of costs, one byte per trigram of its alphabet
plus the word boundary: -log10 of the probability of the third letter after
the two before it, times 16, capped at 255. The probabilities come from a
word frequency list (hermitdave/FrequencyWords, OpenSubtitles 2018, CC
BY-SA 4.0), each word weighted by the logarithm of its count, with add-k
smoothing. The lists are downloaded into vendor/ngrams when missing; the
tables go to data/ngrams_<lang>.bin, which the program embeds.

    python tools/make_ngrams.py            # build the tables and print the calibration
    python tools/make_ngrams.py --check    # the calibration only (the tables as built)

The calibration types the most frequent words of each language, alone and
followed by a comma or a period, right and in the other layout of the
QWERTY/ЙЦУКЕН pair, and judges them as src/lang.rs and src/engine.rs do
(`score` and `decide` here mirror `Lang::score` and `lang::decide`): how
many words typed right the automatic switch converts (false alarms), how
many typed in the other layout it catches, and how often the gesture gives
the word meant, for each pair of thresholds; rates are counted per word
and weighted by the word's count (tokens). The thresholds in lang.rs are
chosen with these numbers.
"""

import math
import struct
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VENDOR = ROOT / "vendor" / "ngrams"
DATA = ROOT / "data"
URL = "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/{lang}/{lang}_50k.txt"

ALPHABETS = {
    "en": "abcdefghijklmnopqrstuvwxyz'",
    "ru": "абвгдежзийклмнопрстуфхцчшщъыьэюяё",
}
# Smoothing: pseudo-count of an unseen trigram.
K = 0.02
# A trigram never seen costs at least this (-log10): in a rare context the
# smoothing alone would make it cheap, while the lists are large enough
# for an unseen trigram to be one the language does not have.
FLOOR = 4.0
SCALE = 16.0

# The keys of the pair, for the calibration: the same key in each layout,
# plain and with Shift.
EN_KEYS = "`qwertyuiop[]asdfghjkl;'zxcvbnm,./" + '~QWERTYUIOP{}ASDFGHJKL:"ZXCVBNM<>?' + "@#$^&"
RU_KEYS = "ёйцукенгшщзхъфывапролджэячсмитьбю." + "ЁЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ," + '"№;:?'
TO_LAYOUT = {"ru": dict(zip(EN_KEYS, RU_KEYS)), "en": dict(zip(RU_KEYS, EN_KEYS))}
OTHER = {"en": "ru", "ru": "en"}

# Mirrors of src/lang.rs: what a sign before or after a word costs, the
# price of a capital inside a word in lower case and of a reading that
# keeps a sign as typed while its letters are converted.
LEAD = {'"': 2.0, "(": 2.3, "«": 2.0, "'": 2.8}
TAIL = {",": 1.0, ".": 1.1, "?": 1.6, "!": 1.7, ":": 2.0, ";": 2.3, ")": 2.3, '"': 2.0, "'": 2.6, "»": 2.0, "…": 2.0}
INNER_CAPITAL = 3.0
KEEP = 1.0
KEEP_SIGN = 0.25
MIN_LETTERS = 3

# The word lists (data/words_<lang>.bin): words seen at least MIN_COUNT
# times, each with the cost of its share of the list (-log10, times 16, in
# a byte). A word's letters cost -log10(LIST_SHARE * P_list + (1 -
# LIST_SHARE) * P_trigrams): a word of the list costs about what its share
# says, any other what the trigrams say, plus -log10(1 - LIST_SHARE).
MIN_COUNT = 3
LIST_SHARE = 0.9
# The share of the margin asked of a word not in the list whose reading in
# the other layout is in it (`lang::LISTED_MARGIN`).
LISTED_MARGIN = 0.5
# Words per block of the packed list: the first in full, the others as
# the length shared with the word before and the rest.
BLOCK = 32
# The signs of a path, an address or code (src/engine.rs NOT_A_WORD).
NOT_A_WORD = "/\\@:#&=%+_~^|<>{}()[]*$`\""


def words_of(lang):
    path = VENDOR / f"{lang}_50k.txt"
    if not path.exists():
        VENDOR.mkdir(parents=True, exist_ok=True)
        url = URL.format(lang=lang)
        print(f"downloading {url}")
        urllib.request.urlretrieve(url, path)
    alphabet = set(ALPHABETS[lang])
    words = []
    for line in path.read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) != 2:
            continue
        word, count = parts[0].lower(), int(parts[1])
        if all(c in alphabet for c in word):
            words.append((word, count))
    return words


def build(lang, words):
    alphabet = ALPHABETS[lang]
    index = {c: i + 1 for i, c in enumerate(alphabet)}
    n = len(alphabet) + 1
    counts = [0.0] * (n * n * n)
    contexts = [0.0] * (n * n)
    for word, count in words:
        weight = math.log2(count + 1)
        seq = [0, 0] + [index[c] for c in word] + [0]
        for i in range(2, len(seq)):
            a, b, c = seq[i - 2], seq[i - 1], seq[i]
            counts[(a * n + b) * n + c] += weight
            contexts[a * n + b] += weight
    table = bytearray(n * n * n)
    for ab in range(n * n):
        total = contexts[ab] + K * n
        for c in range(n):
            p = (counts[ab * n + c] + K) / total
            cost = -math.log10(p)
            if counts[ab * n + c] == 0:
                cost = max(cost, FLOOR)
            table[ab * n + c] = min(255, round(cost * SCALE))
    return table


def listed(words):
    """The word list: word -> cost byte, the counts of a word's spellings
    (`Hello`, `hello`) added up."""
    merged = {}
    for word, count in words:
        merged[word] = merged.get(word, 0) + count
    total = sum(merged.values())
    return {
        w: min(255, round(-math.log10(c / total) * SCALE)) for w, c in merged.items() if c >= MIN_COUNT
    }


def pack(lang, costs):
    """The packed list: u32 the number of blocks, a u32 offset of each
    block into the data after the offsets, then the blocks. A word is its
    letters as indices of the alphabet (1-based), in byte order; in a
    block the first is its length, its letters and its cost byte, each
    other the length it shares with the one before, the length of the rest,
    the rest and its cost byte (`Lang::listed` reads it)."""
    index = {c: i + 1 for i, c in enumerate(ALPHABETS[lang])}
    items = sorted((bytes(index[c] for c in w), q) for w, q in costs.items() if len(w) < 256)
    offsets = []
    data = bytearray()
    for start in range(0, len(items), BLOCK):
        offsets.append(len(data))
        before = b""
        for key, q in items[start : start + BLOCK]:
            if not before:
                data += bytes([len(key)]) + key + bytes([q])
            else:
                shared = 0
                while shared < min(len(before), len(key)) and before[shared] == key[shared]:
                    shared += 1
                rest = key[shared:]
                data += bytes([shared, len(rest)]) + rest + bytes([q])
            before = key
    head = struct.pack("<I", len(offsets)) + b"".join(struct.pack("<I", o) for o in offsets)
    return head + bytes(data)


def unpack(lang, packed):
    """The list back from `pack`, for the check that both agree."""
    alphabet = ALPHABETS[lang]
    blocks = struct.unpack_from("<I", packed, 0)[0]
    base = 4 + 4 * blocks
    firsts = {base + o for o in struct.unpack_from(f"<{blocks}I", packed, 4)}
    out = {}
    pos = base
    while pos < len(packed):
        if pos in firsts:
            n = packed[pos]
            key = packed[pos + 1 : pos + 1 + n]
            pos += 1 + n
        else:
            shared, n = packed[pos], packed[pos + 1]
            key = key[:shared] + packed[pos + 2 : pos + 2 + n]
            pos += 2 + n
        out["".join(alphabet[i - 1] for i in key)] = packed[pos]
        pos += 1
    return out


def mix(trigrams, list_cost):
    """The letters' cost: the trigrams' sum, the list's cost (a byte's
    value / 16) or None (`lang::mix`)."""
    a = trigrams - math.log10(1 - LIST_SHARE)
    if list_cost is None:
        return a
    b = list_cost - math.log10(LIST_SHARE)
    lo, hi = min(a, b), max(a, b)
    return lo - math.log10(1 + 10 ** (lo - hi))


def cost(table, alphabet, word):
    """The mean cost per trigram of `word`, or None for a letter outside."""
    index = {c: i + 1 for i, c in enumerate(alphabet)}
    n = len(alphabet) + 1
    try:
        seq = [0, 0] + [index[c] for c in word] + [0]
    except KeyError:
        return None
    total = 0
    for i in range(2, len(seq)):
        total += table[(seq[i - 2] * n + seq[i - 1]) * n + seq[i]]
    return total / (len(seq) - 2) / SCALE


def score(model, lang, reading):
    """A reading as a word of `lang` with signs about it (`Lang::score`):
    (total cost, letters' mean cost per trigram, letters, in the list), or
    None. `model`: the trigram table and the word list (or None)."""
    table, costs = model
    alphabet = ALPHABETS[lang]
    is_letter = [c.lower() in alphabet for c in reading]
    if not any(is_letter):
        return None
    first = is_letter.index(True)
    last = len(reading) - is_letter[::-1].index(True)
    core = reading[first:last]
    if not all(is_letter[first:last]):
        return None
    edges = 0.0
    for c in reading[:first]:
        if c not in LEAD:
            return None
        edges += LEAD[c]
    for c in reading[last:]:
        if c not in TAIL:
            return None
        edges += TAIL[c]
    if any(c.isupper() for c in core[1:]) and any(c.islower() for c in core):
        edges += INNER_CAPITAL
    mean = cost(table, alphabet, core.lower())
    trigrams = len(core) + 1
    q = costs.get(core.lower()) if costs else None
    letters = mix(mean * trigrams, None if q is None else q / SCALE)
    return (letters + edges, mean, len(core), q is not None)


def readings(keys):
    """The readings of a word's keys, (typed, other) pairs: each a string
    and its price, all keys in the other layout first, then those keeping
    the signs typed at either end (`Engine::readings`)."""
    n = len(keys)
    signs = [not t.isalnum() and not t.isspace() for t, _ in keys]
    lead = min(3, next((i for i, s in enumerate(signs) if not s), n))
    tail = min(3, next((i for i, s in enumerate(reversed(signs)) if not s), n))

    def price(kept):
        if not kept:
            return 0.0
        return KEEP if any(o.isalnum() for _, o in kept) else KEEP_SIGN

    out = []
    for a in range(lead + 1):
        for b in range(tail + 1):
            if a + b >= n:
                continue
            s = "".join(t if i < a or i >= n - b else o for i, (t, o) in enumerate(keys))
            out.append((s, price(keys[:a]) + price(keys[n - b :])))
    return out


def decide(models, keys, cur, margin, cap, auto):
    """The gesture's (auto False) or the automatic switch's choice for a
    word's keys typed in `cur`'s layout: the string shown after, or None
    when the automatic switch leaves it (`lang::choose`)."""
    oth = OTHER[cur]
    if auto:
        if any(t.isdigit() for t, _ in keys):
            return None
        for i, (t, o) in enumerate(keys):
            both_signs = not t.isalnum() and not o.isalnum()
            edge_ok = (i == 0 and o in LEAD) or (i == len(keys) - 1 and o in TAIL)
            if both_signs and t in NOT_A_WORD and not edge_ok:
                return None
    typed = score(models[cur], cur, "".join(t for t, _ in keys))
    best = None
    for s, price in readings(keys):
        sc = score(models[oth], oth, s)
        if sc is None:
            continue
        # A word of the list is plausible whatever its trigrams.
        if auto and (sc[2] < MIN_LETTERS or (sc[1] > cap and not sc[3])):
            continue
        if best is None or sc[0] + price < best[0]:
            best = (sc[0] + price, s, sc[3])
    if not auto:
        return best[1] if best else "".join(o for _, o in keys)
    if best is None:
        return None
    if best[2] and typed is not None and not typed[3]:
        margin *= LISTED_MARGIN
    if typed is None or typed[0] - best[0] > margin * (typed[2] + 1):
        return best[1]
    return None


def companion(models, keys, cur):
    """A short word before a word converted, typed in `cur`'s layout: the
    best reading in the other layout that is a word of the list, if it
    costs less than the word as typed (`lang::choose`, `Judge::Companion`)."""
    oth = OTHER[cur]
    typed = score(models[cur], cur, "".join(t for t, _ in keys))
    best = None
    for s, price in readings(keys):
        sc = score(models[oth], oth, s)
        if sc is None or not sc[3]:
            continue
        if best is None or sc[0] + price < best[0]:
            best = (sc[0] + price, s)
    if best is None:
        return None
    if typed is None or best[0] < typed[0]:
        return best[1]
    return None


def calibrate_short(models, words):
    """Words of fewer than MIN_LETTERS letters, which are not judged alone:
    typed blind before a word converted, how many are converted with it;
    typed right (a word of the other language follows, typed blind), how
    many are converted all the same."""
    print("\nshort words before a word converted; per word / weighted by count")
    for lang in ("en", "ru"):
        oth = OTHER[lang]
        to_oth = TO_LAYOUT[oth]
        short = [(w, c) for w, c in words[lang][:20000] if len(w) < MIN_LETTERS]
        total = sum(c for _, c in short)
        blind = [(c, companion(models, [(to_oth.get(ch, ch), ch) for ch in w], oth) == w) for w, c in short]
        right = [(c, companion(models, [(ch, to_oth.get(ch, ch)) for ch in w], lang) is not None) for w, c in short]
        print(f"  {lang} ({len(short)}): typed blind, caught {rate(blind, total)}; typed right, converted {rate(right, total)}")


def calibrate(models, words):
    """Words typed right and in the other layout, with a sign after them
    and without: what the automatic switch and the gesture make of them."""
    pairs = ((1.0, 3.0), (1.3, 2.5), (1.5, 2.5), (2.0, 2.5), (2.5, 2.0))
    for lang in ("en", "ru"):
        oth = OTHER[lang]
        to_oth = TO_LAYOUT[oth]
        top = [(w, c) for w, c in words[lang][:20000] if len(w) >= 2]
        total = sum(c for _, c in top)
        print(f"\n{lang}: {len(top)} words; per word / weighted by count")
        for sign in ("", ",", "."):
            # Right: typed in its own layout. Blind: every key pressed as in
            # its own layout while the other was on (`ghbdtn/` for
            # `привет.`). Seen: the letters blind, the sign as the other
            # layout has it (`ghbdtn.`).
            cases = {
                "right": [(w, c, [(ch, to_oth.get(ch, ch)) for ch in w + sign], None) for w, c in top],
                "blind": [(w, c, [(to_oth.get(ch, ch), ch) for ch in w + sign], w + sign) for w, c in top],
            }
            if sign:
                cases["seen"] = [
                    (w, c, [(to_oth.get(ch, ch), ch) for ch in w] + [(sign, TO_LAYOUT[lang].get(sign, sign))], w + sign)
                    for w, c in top
                ]
            print(f"  {repr(sign) if sign else 'no sign'}")
            for kind, items in cases.items():
                cur = lang if kind == "right" else oth
                if kind != "right":
                    ok = [(c, decide(models, k, cur, 0, 0, False) == want) for _, c, k, want in items]
                    print(f"    {kind:5} gesture right: {rate(ok, total)}")
                for margin, cap in pairs:
                    ok = [(c, decide(models, k, cur, margin, cap, True) == want) for _, c, k, want in items]
                    if kind == "right":
                        bad = [(c, not good) for c, good in ok]
                        print(f"    {kind:5} margin {margin} cap {cap}: false alarms {rate(bad, total)}")
                    else:
                        print(f"    {kind:5} margin {margin} cap {cap}: caught {rate(ok, total)}")


def rate(flags, total):
    """`flags`: (count, true or false); the share true, per word and by count."""
    n = sum(1 for _, f in flags if f)
    weighted = sum(c for c, f in flags if f)
    return f"{n / len(flags):7.3%} / {weighted / total:7.3%}"


def main():
    words = {lang: words_of(lang) for lang in ALPHABETS}
    if "--check" not in sys.argv:
        for lang in ALPHABETS:
            path = DATA / f"ngrams_{lang}.bin"
            table = build(lang, words[lang])
            DATA.mkdir(exist_ok=True)
            path.write_bytes(table)
            print(f"{path.relative_to(ROOT)}: {len(table)} bytes from {len(words[lang])} words")
            costs = listed(words[lang])
            packed = pack(lang, costs)
            assert unpack(lang, packed) == costs
            path = DATA / f"words_{lang}.bin"
            path.write_bytes(packed)
            print(f"{path.relative_to(ROOT)}: {len(packed)} bytes, {len(costs)} words")
    # The calibration on words the tables have not seen: every tenth word
    # is held out, and tables without them are built for it alone.
    held_out = {lang: [w for i, w in enumerate(words[lang]) if i % 10 == 0] for lang in ALPHABETS}
    rest = {lang: [w for i, w in enumerate(words[lang]) if i % 10 != 0] for lang in ALPHABETS}
    tables = {lang: build(lang, rest[lang]) for lang in ALPHABETS}
    costs = {lang: listed(words[lang]) for lang in ALPHABETS}
    print()
    print("calibration on every tenth word, with tables built without them; the words in the list")
    calibrate({lang: (tables[lang], costs[lang]) for lang in ALPHABETS}, held_out)
    # Short words are few and the most frequent of all: all of them, with
    # the tables and the list as built.
    full = {lang: (build(lang, words[lang]), costs[lang]) for lang in ALPHABETS}
    calibrate_short(full, words)
    print()
    print("the same with the words not in the list (a word the list does not have)")
    for lang in ALPHABETS:
        for w, _ in held_out[lang]:
            costs[lang].pop(w, None)
    calibrate({lang: (tables[lang], costs[lang]) for lang in ALPHABETS}, held_out)


if __name__ == "__main__":
    main()
