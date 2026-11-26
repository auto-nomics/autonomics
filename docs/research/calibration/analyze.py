"""Occupancy-matrix calibration for one PubMed slice. Stdlib only.

Usage: python analyze.py slice.json out_dir [A|B] [strict]
Input: JSON list of records from fetch.py (pmid, year, title, abstract, mesh, keywords).
The protocol (decision rule, matrix definition) was fixed before running; see protocol_zh.md.
"""
import json, random, re, sys
from collections import Counter
from pathlib import Path

FREEZE = 2022          # cells occupied by papers with year <= FREEZE are "taken" at the freeze point
PRIMARY_END = 2025     # primary outcome window: FREEZE+1 .. PRIMARY_END
SECONDARY_END = 2026
N_BOOT = 1000
MIN_DIFF_PP = 10.0     # percentage points

ROWS = {
    "spatial": r"spatial transcriptom|visium|slide-seq|merfish|seqfish|xenium|cosmx|stereo-seq|spatial omics|spatial profilin|spatially resolved",
    "epigenome": r"\batac\b|chromatin accessib|methylation|methylome|epigenom|cut&tag|cut-and-tag|histone|3d genome|chromatin conformation|\bhi-c\b",
    "multiome": r"multiome|paired (rna|transcriptome|atac|epigenome)|joint profilin|simultaneous(ly)? (profilin|measur)",
    "immune_repertoire": r"t[- ]cell receptor|b[- ]cell receptor|\btcr\b|\bbcr\b|immunorepertoire|immune repertoire|\bvdj\b",
    "proteomics": r"cite-seq|proteom|cytof|mass cytometr|antibody-derived tag|\badt\b|surface protein|protein expression",
    "perturbation": r"crispr|perturb-seq|knockout|knock-out|knockdown|gene editing|perturbation",
    "metabolomics": r"metabolom|lipidom|single-cell metabol|mass spectrometry imaging|\bmaldi\b|metabolite profilin|single-cell mass spec",
    "lineage_dynamics": r"lineage tracing|cell fate|metabolic labeling|clonal|rna velocity|pseudotime|\btrajector",
    "genomics_variants": r"single-cell dna|scdna|somatic mutation|copy number|\bcnv\b|mitochondrial dna|\bmtdna\b|\bgwas\b|single nucleotide polymorphism|\bsnps?\b|risk variant|genotype",
    "ipsc_organoid": r"organoid|ipsc|induced pluripotent",
    "animal_in_vivo": r"\bmice\b|\bmouse\b|murine|\brats?\b|rodent|macaque|monkey|drosophila|zebrafish|5xfad|tg4510|app/ps1|3xtg|ck-p25|transgenic",
    "orthogonal_assays": r"electrophysi|patch-clamp|patch clamp|calcium imag|immunohistochem|immunofluoresc|immunocytochem|electron microscop|immunostain|western blot|qpcr|histolog",
}
COLS = {
    "amyloid": r"amyloid|aβ|plaque|app/ps1|5xfad|beta-amyloid",
    "tau": r"\btau\b|neurofibrillar|mapt|tangle",
    "microglia": r"microglia",
    "astrocytes": r"astrocyt",
    "oligo_myelin": r"oligodendrocyt|\bopcs?\b|myelin",
    "vasculature_bbb": r"vascular|endothelial|blood-brain|blood brain barrier|pericyte|\bbbb\b",
    "peripheral_adaptive_immune": r"t[- ]cells?\b|b[- ]cells?\b|lymphocyte|leukocyte|monocyte|neutrophil|adaptive immun|peripheral immun|natural killer",
    "genetic_risk": r"apoe|familial|presenilin|\bgwas\b|polygenic|risk variant|treml2",
    "sex": r"\bsex\b|female|\bmale\b|gender|sex-specific|sexual dimorph",
    "human_tissue_patients": r"patient|human brain|postmortem|post-mortem|autopsy|donor|human (cortex|hippocamp|tissue|brain)|brains from|individuals with|subjects with",
    "early_presymptomatic": r"preclinical|presymptomatic|asymptomatic|prodromal|early-onset|late-onset|early stage|early-stage|earliest|pre-symptomatic|mild cognitive",
    "specific_regions": r"hippocamp|entorhinal|subiculum|thalam|striat|cerebell|brainstem|brain stem|substantia nigra|hindbrain|spinal|frontal|parietal|temporal|occipital|\bpons\b|medulla|olfactory|retina",
    "peripheral_biofluid": r"plasma|serum|\bcsf\b|cerebrospinal|blood|biofluid|urine|saliva",
    "neurodegeneration_cell_loss": r"cell death|neuron loss|neuronal loss|apoptosis|necrosis|necroptosis|neurodegenerat",
    "clearance_phagocytosis": r"autophag|lysosom|endosom|golgi|endoplasmic reticulum|phagocyto|lipofuscin|proteostas|ubiquitin|proteasome|mitophagy",
    "organelles_metabolism": r"mitochondri|glycoly|fatty acid|cholesterol|lipid droplet|metabolic",
    "copathology": r"alpha-synuclein|α-synuclein|tdp-43|tdp43|lew[y]? bod|co-patholog|copatholog|cerebral amyloid angiopathy|vascular cognitive",
    "aging": r"aging|ageing|\baged\b|senescen|older adults|elderly",
}
ROW_RE = [(k, re.compile(v)) for k, v in ROWS.items()]
COL_RE = [(k, re.compile(v)) for k, v in COLS.items()]
# Mode B (finer resolution, chosen because mode A had too few empty cells at the freeze point; the
# choice depends only on pre-2023 data): capability x topic x platform. The two platform rows are
# then dropped from the capability axis.
PLATFORMS = {
    "human_tissue": r"patient|human|postmortem|post-mortem|autopsy|donor|brains from|individuals|subjects",
    "animal": r"\bmice\b|\bmouse\b|murine|\brats?\b|rodent|macaque|monkey|transgenic|5xfad|app/ps1|3xtg|in vivo",
    "ipsc_organoid": ROWS["ipsc_organoid"],
}
PLAT_RE = [(k, re.compile(v)) for k, v in PLATFORMS.items()]
MODE = sys.argv[3] if len(sys.argv) > 3 else "A"
# STRICT: flags from title + MeSH + author keywords only (no incidental abstract mentions), reviews dropped
STRICT = len(sys.argv) > 4 and sys.argv[4] == "strict"
if MODE == "B":
    DROPPED_ROWS = {"ipsc_organoid", "animal_in_vivo"}
else:
    DROPPED_ROWS, PLAT_RE = set(), [("<all>", None)]
DIMS = ([i for i, k in enumerate(ROWS) if k not in DROPPED_ROWS], list(range(len(COLS))), list(range(len(PLAT_RE))))
CELLS = [(i, j, k) for i in DIMS[0] for j in DIMS[1] for k in DIMS[2]]
AXES = (ROWS, COLS, PLATFORMS if MODE == "B" else {"<all>": ""})


def load(path):
    recs, dropped = [], 0
    for x in json.loads(Path(path).read_text()):
        try:
            year = int(x["year"])
        except (ValueError, TypeError):
            dropped += 1
            continue
        if STRICT and re.search(r"review|editorial|comment|letter|erratum|retracted", x.get("pubtypes", ""), re.I):
            continue
        parts = [x["title"], x["mesh"], x["keywords"]] if STRICT else [x["title"], x["abstract"], x["mesh"], x["keywords"]]
        blob = " ".join(parts).lower()
        recs.append({"year": year,
                     "rows": [i for i, (_, rx) in enumerate(ROW_RE) if rx.search(blob)],
                     "cols": [j for j, (_, rx) in enumerate(COL_RE) if rx.search(blob)],
                     "plats": [k for k, (_, rx) in enumerate(PLAT_RE) if rx is None or rx.search(blob)]})
    return recs, dropped


def analyse(recs):
    """Return dict with per-cell stats. `recs` may be a bootstrap resample."""
    pre = [x for x in recs if x["year"] <= FREEZE]
    post = [x for x in recs if FREEZE < x["year"]]
    n = len(pre)
    row_n = Counter(i for x in pre for i in x["rows"])
    col_n = Counter(j for x in pre for j in x["cols"])
    plat_n = Counter(k for x in pre for k in x["plats"])
    pre_cnt = Counter((i, j, k) for x in pre for i in x["rows"] if i in DIMS[0] for j in x["cols"] for k in x["plats"])
    first = {}
    for x in post:
        for i in x["rows"]:
            if i not in DIMS[0]:
                continue
            for j in x["cols"]:
                for k in x["plats"]:
                    key = (i, j, k)
                    if key not in first or x["year"] < first[key]:
                        first[key] = x["year"]
    post_cnt = Counter((i, j, k) for x in post if x["year"] <= PRIMARY_END
                       for i in x["rows"] if i in DIMS[0] for j in x["cols"] for k in x["plats"])
    cells = []
    for (i, j, k) in CELLS:
        # expected occupancy under independence of the axes: product of axis marginals / N^(dims-1)
        e = row_n[i] * col_n[j] * plat_n[k] / n ** 2 if n else 0.0
        f = first.get((i, j, k))
        cells.append({"row": list(ROWS)[i], "col": list(COLS)[j], "plat": list(AXES[2])[k], "e": e,
                      "pre": pre_cnt[(i, j, k)], "first": f,
                      "filled_primary": f is not None and f <= PRIMARY_END,
                      "filled_secondary": f is not None and f <= SECONDARY_END,
                      "filled2": post_cnt[(i, j, k)] >= 2})
    return {"n_pre": n, "n_post": len(post), "row_n": row_n, "col_n": col_n, "cells": cells}


def tertiles(cells):
    """Split empty cells into low/mid/high by expected count. Returns (low, high, cut values)."""
    empty = sorted((c for c in cells if c["pre"] == 0), key=lambda c: c["e"])
    k = len(empty) // 3
    return empty[:k], empty[-k:], (empty[k - 1]["e"], empty[-k]["e"]) if k else (0, 0)


def rate(cs, key="filled_primary"):
    return 100.0 * sum(c[key] for c in cs) / len(cs) if cs else float("nan")


def boot(recs, key, seed=20261125):
    rng = random.Random(seed)
    out = []
    for _ in range(N_BOOT):
        s = [rng.choice(recs) for _ in recs]
        lo, hi, _ = tertiles(analyse(s)["cells"])
        if lo and hi:
            out.append(rate(hi, key) - rate(lo, key))
    out.sort()
    return out[int(0.025 * len(out))], out[int(0.975 * len(out))]


def main():
    recs, dropped = load(sys.argv[1])
    out_dir = Path(sys.argv[2]); out_dir.mkdir(parents=True, exist_ok=True)
    res = analyse(recs)
    cells = res["cells"]
    lo, hi, (lo_cut, hi_cut) = tertiles(cells)
    empty = [c for c in cells if c["pre"] == 0]
    taken_post = sum(1 for c in cells if c["pre"] == 0 and c["first"] is not None)
    print(f"mode={MODE} strict={STRICT}")
    print(f"records={len(recs)} dropped_no_year={dropped} pre(<= {FREEZE})={res['n_pre']} post={res['n_post']}")
    occ = sum(1 for c in cells if c["pre"] > 0)
    print(f"cells={len(cells)} occupied at freeze={occ} empty={len(empty)}")
    print(f"empty cells filled 2023+ : {taken_post}/{len(empty)} ({100*taken_post/len(empty):.0f}%)")
    print(f"empty cells never filled : {len(empty)-taken_post}")
    for name, cs in (("low", lo), ("high", hi)):
        print(f"{name:5s} n={len(cs):3d} e<={max(c['e'] for c in cs):.2f} "
              f"primary={rate(cs):.0f}% secondary={rate(cs,'filled_secondary'):.0f}% two_papers={rate(cs,'filled2'):.0f}%")
    print(f"e cuts: low<={lo_cut:.2f} high>{hi_cut:.2f}")
    verdict = {}
    for key in ("filled_primary", "filled_secondary", "filled2"):
        d = rate(hi, key) - rate(lo, key)
        ci = boot(recs, key)
        ok = d >= MIN_DIFF_PP and ci[0] > 0
        verdict[key] = (d, ci, ok)
        print(f"{key:17s} diff={d:+.1f}pp boot95=[{ci[0]:+.1f}, {ci[1]:+.1f}] -> {'PASS' if ok else 'FAIL'}")
    print("cumulative fill of empty cells by year:")
    for y in range(FREEZE + 1, SECONDARY_END + 1):
        print(f"  {y}: low {100*sum(c['first'] is not None and c['first'] <= y for c in lo)/len(lo):.0f}%  "
              f"high {100*sum(c['first'] is not None and c['first'] <= y for c in hi)/len(hi):.0f}%")
    json.dump({"n_pre": res["n_pre"], "n_post": res["n_post"], "row_n": dict(res["row_n"]), "col_n": dict(res["col_n"]),
               "mode": MODE, "strict": STRICT, "cells": cells, "tertile_cuts": [lo_cut, hi_cut],
               "verdict": {k: {"diff_pp": v[0], "ci95": v[1], "pass": v[2]} for k, v in verdict.items()}},
              open(out_dir / "results.json", "w"), indent=1)
    with open(out_dir / "cells.csv", "w") as f:
        f.write("row,col,plat,e_expected,pre_papers,first_fill_year,filled_primary,filled_secondary\n")
        for c in cells:
            f.write(f"{c['row']},{c['col']},{c.get('plat','')},{c['e']:.3f},{c['pre']},{c['first'] or ''},{int(c['filled_primary'])},{int(c['filled_secondary'])}\n")


if __name__ == "__main__":
    main()
