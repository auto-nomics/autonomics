"""Occupancy map for topic selection: capability x disease/topic in the vascular single-cell literature.

Usage: python occupancy_vasc.py corpus.json out_dir
title flags = title only, research articles (reviews etc. dropped); consistent across years because
              recent PubMed records have no MeSH or keywords yet.
loose flags = any mention in title, abstract, MeSH or keywords, all records (what is merely touched).
"""
import csv, json, re, sys
from collections import Counter
from pathlib import Path

BASE = 2023  # occupancy baseline; 2024-2026 is the competitor window
YEARS = [2024, 2025, 2026]
NON_RESEARCH = re.compile(r"review|editorial|comment|letter|erratum|retracted|news|biography|interview|congress", re.I)

ROWS = {
    "spatial": r"spatial",
    "epigenome": r"\batac\b|chromatin|methylation|methylome|epigenom|cut&tag|histone|\bhi-c\b|conformation",
    "multiome": r"multiome|multi-omic|multiomic",
    "immune_repertoire": r"t[- ]cell receptor|\btcr\b|\bbcr\b|repertoire|\bvdj\b",
    "proteomics_cell": r"cite-seq|cytof|mass cytometr|antibody-derived tag|\badt\b|single-cell proteom|flow cytometr",
    "metabolomics": r"metabolom|lipidom|mass spectrometry|\bmaldi\b|metabolite|lipid profilin",
    "lineage_dynamics": r"lineage|cell fate|rna velocity|pseudotime|trajector|cell-cell communication|cellchat|niche",
    "genetics_causal": r"\bgwas\b|eqtl|mendelian|colocali|polygenic|risk score|genome-wide association|variant",
    "singlecell_genomics": r"single-cell dna|scdna|somatic mutation|copy number|\bcnv\b|mitochondrial dna|clonal hematopoies|somatic variant|genotype",
    "ipsc_organoid": r"organoid|ipsc|induced pluripotent",
    "perturbation": r"crispr|perturb|knockout|knock-out|knockdown|gene editing|screening|\bsirna\b|loss-of-function|overexpress",
    "animal_model": r"\bmice\b|\bmouse\b|murine|\brats?\b|rodent|apoe|ldlr|ligation|wire injury|high-fat|high fat|zebrafish|\brabbits?\b|\bpigs?\b|animal model",
    "histology_orthogonal": r"immunohistochem|immunofluoresc|immunocytochem|electron microscop|histolog|immunostain|western blot|qpcr|verhoeff|masson|oil red|trichrome|elisa",
    "hemodynamics": r"shear stress|hemodynamic|haemodynamic|blood flow|oscillatory shear|cyclic stretch|mechanotransduction|wall shear|disturbed flow|laminar flow|stretch|flow-induced|flow induced",
    "clinical_cohort": r"cohort|longitudinal|follow-up|follow up|registry|biobank|multicent|prospective|retrospective|case-control|predict|prognos|outcome|patients|diagnos|clinical",
    "imaging_clinical": r"intravascular ultrasound|\bivus\b|optical coherence|near-infrared|\bnirs\b|photoacoustic|fdg-pet|\bpet\b|computed tomography|\bcta\b|magnetic resonance|\bmri\b|digital subtraction|duplex|b-mode|ultrasound|angiograph|intravascular imaging",
    "liquid_biopsy": r"\bplasma\b|\bserum\b|circulating|extracellular vesicle|exosome|\bcfdna\b|\bctdna\b|\bpbmc\b|peripheral blood|buffy coat|whole blood|\burine\b|cell-free|microrna",
    "plasma_omics": r"olink|somascan|proteomic|lipidomic|aptamer|proteom",
    "machine_learning": r"machine learning|deep learning|neural network|foundation model|large language model|artificial intelligence|graph neural|transfer learning|generative|self-supervised|autoencoder|\bai\b",
    "organoid_onchip": r"on-a-chip|on a chip|on-chip|microfluidic|microphysiolog|engineered vessel|tissue-engineered|vascular organoid",
    "functional_validation": r"\bsirna\b|inhibitor|blocking antibody|luciferase|co-cultur|tube formation|matrigel|migration assay|adhesion assay|permeability|monolayer|scratch",
    "development": r"\bdevelopment\b|embryo|fetal|foetal|neonatal|morphogenesis",
    "therapy_translation": r"nanoparticle|nanomedicine|drug delivery|phage display|antibody therapy|drug target|drug repurpos|small molecule|clinical trial|randomized|therapeutic|treatment response|therapy",
}
COLS = {
    "atherosclerosis": r"atherosclero|plaque",
    "cad_mi": r"coronary artery disease|acute coronary|myocardial infarction|percutaneous coronary|stemi|nstemi|\bcad\b",
    "aaa": r"abdominal aortic aneurysm|\baaa\b",
    "taad": r"aortic aneurysm|thoracic aortic|aortic dissection|\btaad?\b|type [ab] aortic|ascending aorta|aortic wall",
    "hereditary_aortopathy": r"marfan|loeys-dietz|ehlers-danlos|fibrillin|fbn1|familial aortic|bicuspid",
    "pad_cli": r"peripheral artery|peripheral arterial|peripheral vascular|critical limb|limb ischemi|lower extremity arter|buerger|thromboangiitis|\bpad\b",
    "stroke": r"stroke|cerebral ischemi|intracranial atherosclero|intracranial arter|middle cerebral|\bmcao\b|carotid arter|carotid stenosis|transient ischemic|cerebrovascular",
    "csvd": r"small vessel|small-vessel|cadasil|cerebral amyloid angiopathy|leukoaraiosis|white matter lesion|microbleed|lacunar|vascular cognitive|vascular dementia",
    "intracranial_aneurysm_avm": r"intracranial aneurysm|cerebral aneurysm|unruptured aneurysm|brain arteriovenous|\bbavm\b|arteriovenous malformation|\bavm\b|cavernous malformation|arteriovenous fistula",
    "calcification": r"calcification|calcified|calcific",
    "hypertension": r"hypertension|hypertensive|arterial stiffness",
    "pulmonary_vascular": r"pulmonary hypertension|pulmonary arterial hypertension|chronic thromboembolic|pulmonary vascular|pulmonary embolis|\bpah\b",
    "venous": r"venous|varicose|deep vein|\bdvt\b|thromboembol|saphenous|vein graft|venous thrombosis",
    "microvascular_angina": r"microvascular|microvasculature|microcirculation|\bminoca\b|\bino?ca\b|coronary artery spasm|vasospastic|coronary flow reserve|cardiac syndrome x|\bcmvd\b",
    "vasculitis": r"vasculitis|takayasu|giant cell arteritis|behcet|behçet|kawasaki|\banca\b|polyarteritis|temporal arteritis|purpura",
    "restenosis_graft": r"restenosis|neointima|in-stent|graft vasculopathy|transplant vasculopathy|vein graft|intimal hyperplasia|arteriovenous fistula|vascular access|stent|bypass|angioplasty|graft",
    "diabetic_vascular": r"diabet",
    "retina_eye": r"retina|retinal|choroid|ophthalm|retinopath",
    "kidney_vascular": r"renal artery|nephrosclero|hypertensive nephro|chronic kidney|\bckd\b|diabetic kidney|diabetic nephro|glomerul|kidney",
    "placental": r"preeclampsia|pre-eclampsia|placenta|placental|gestational",
    "radiation": r"radiation|irradiation|radiotherapy",
    "portal_hepatic": r"portal hypertension|cirrho|splanchnic|mesenteric|hepatopulmonary|portosystemic",
    "scad_fmd": r"spontaneous coronary artery dissection|\bscad\b|fibromuscular dysplasia|\bfmd\b|artery dissection",
    "vascular_anomalies": r"malformation|hemangioma|haemangioma|angiodysplasia|telangiectasia|\bhht\b|vascular anomal",
    "sepsis_covid": r"sepsis|septic|endotox|covid|sars-cov",
    "vas_aging": r"aging|ageing|\baged\b|senescen|elderly|older adults",
    "tumor_endothelium": r"tumou?r|cancer|carcinoma|glioma|melanoma|sarcoma|neoplasm|metasta|oncolog",
    "lymphatic": r"lymphatic",
    "inflammation": r"inflammator|inflammat",
    "thrombosis": r"thromb|embol",
    "endmt": r"endothelial-to-mesenchymal|endothelial-mesenchymal|endothelial to mesenchymal|endmt",
    "vsmc": r"smooth muscle|\bvsmc|contractile|synthetic|phenotypic switching",
    "angiogenesis": r"angiogen|arteriogen|neovascular|collateral|revasculari",
}
NON_CANDIDATE = {"vas_aging", "tumor_endothelium", "lymphatic", "sepsis_covid", "retina_eye", "placental",
                 "inflammation", "thrombosis", "endmt", "vsmc", "angiogenesis"}
ROW_RE = [(k, re.compile(v, re.I)) for k, v in ROWS.items()]
COL_RE = [(k, re.compile(v, re.I)) for k, v in COLS.items()]


def flags(blob, re_list):
    return [i for i, (_, rx) in enumerate(re_list) if rx.search(blob)]


def load(path):
    recs = []
    for x in json.loads(Path(path).read_text())["records"]:
        try:
            year = int(x["year"])
        except (TypeError, ValueError):
            continue
        r = {"year": year, "mesh": bool(x["mesh"]),
             "nonresearch": bool(NON_RESEARCH.search(x.get("pubtypes", "")))}
        r["rt"] = [] if r["nonresearch"] else flags(x["title"], ROW_RE)
        r["ct"] = [] if r["nonresearch"] else flags(x["title"], COL_RE)
        loose = " ".join([x["title"], x["abstract"], x["mesh"], x["keywords"]])
        r["rl"], r["cl"] = flags(loose, ROW_RE), flags(loose, COL_RE)
        recs.append(r)
    return recs


def main():
    recs = load(sys.argv[1])
    out = Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    pre = [x for x in recs if x["year"] <= BASE and not x["nonresearch"]]
    n = len(pre)
    row_n = Counter(i for x in pre for i in x["rt"])
    col_n = Counter(j for x in pre for j in x["ct"])
    pre_cnt = Counter((i, j) for x in pre for i in x["rt"] for j in x["ct"])
    new = [x for x in recs if x["year"] in YEARS and not x["nonresearch"]]
    s_new = Counter((i, j) for x in new for i in x["rt"] for j in x["ct"])
    l_new = Counter((i, j) for x in recs if x["year"] in YEARS for i in x["rl"] for j in x["cl"])
    first = {}
    for y in YEARS:
        for x in recs:
            if x["year"] != y or x["nonresearch"]:
                continue
            for i in x["rt"]:
                for j in x["ct"]:
                    first.setdefault((i, j), y)
    print("records", len(recs), "| baseline <= %d: %d" % (BASE, n))
    print("share with MeSH by year:", " ".join(
        "%d:%.0f%%" % (y, 100 * sum(x["mesh"] for x in recs if x["year"] == y) / max(1, sum(1 for x in recs if x["year"] == y)))
        for y in [2022, 2023, 2024, 2025, 2026]))
    print("\nROWS  title-flag papers: baseline / 2024-26")
    for i, k in enumerate(ROWS):
        print("  %-22s %5d %5d" % (k, row_n[i], sum(1 for x in new if i in x["rt"])))
    print("\nCOLS  title-flag papers: baseline / 2024-26")
    for j, k in enumerate(COLS):
        print("  %-28s %5d %5d%s" % (k, col_n[j], sum(1 for x in new if j in x["ct"]), "  (context)" if k in NON_CANDIDATE else ""))
    cells = []
    for i in range(len(ROWS)):
        for j in range(len(COLS)):
            cells.append({"row": list(ROWS)[i], "col": list(COLS)[j], "e": row_n[i] * col_n[j] / n,
                          "pre": pre_cnt[(i, j)], "s_new": s_new[(i, j)], "l_new": l_new[(i, j)],
                          "first_new": first.get((i, j))})
    with open(out / "cells.csv", "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["row", "col", "expected", "papers_to_2023", "title_papers_2024_26", "mentions_2024_26", "first_new_year"])
        for c in cells:
            w.writerow([c["row"], c["col"], "%.2f" % c["e"], c["pre"], c["s_new"], c["l_new"], c["first_new"] or ""])
    gaps = [c for c in cells if c["pre"] == 0 and c["col"] not in NON_CANDIDATE]
    persist = sorted((c for c in gaps if c["s_new"] == 0), key=lambda c: -c["e"])
    once = sorted((c for c in gaps if c["s_new"] == 1), key=lambda c: -c["e"])
    print("\ndisease cells empty at end of %d: %d | 2024-26 title-level papers: >=2 in %d, exactly 1 in %d, still 0 in %d"
          % (BASE, len(gaps), len(gaps) - len(persist) - len(once), len(once), len(persist)))
    print("\nSTILL EMPTY, top 70 by expected count   (expected | mentions 2024-26)")
    for c in persist[:70]:
        print("  %5.2f | %3d | %-20s x %s" % (c["e"], c["l_new"], c["row"], c["col"]))
    print("\nEXACTLY ONE title-level paper 2024-26, top 40   (expected | mentions | year)")
    for c in once[:40]:
        print("  %5.2f | %3d | %d | %-20s x %s" % (c["e"], c["l_new"], c["first_new"], c["row"], c["col"]))
    json.dump({"n_base": n, "cells": cells}, open(out / "occupancy.json", "w"), indent=1)


if __name__ == "__main__":
    main()
