"""Public-resource inventory for the vascular diseases in occupancy_vasc.py: human Series in GEO.

Usage: python geo_inventory.py out_dir
For every disease: number of human GSEs (all, and single-cell/spatial) and, for the single-cell
subset, the number of samples and the largest series. Stdlib only; uses NCBI E-utilities.
"""
import json, sys, time, urllib.parse, urllib.request
from pathlib import Path

BASE = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/"
SC = '(single cell[Title] OR single-cell[Title] OR "single nucleus"[Title] OR single-nucleus[Title] OR snRNA[Title] OR scRNA[Title] OR spatial[Title] OR "single cell"[Description] OR "single-cell"[Description] OR "single nucleus"[Description] OR snRNA[Description] OR "single-nucleus"[Description] OR "single-cell sequencing"[Description])'
DIS = {
    "atherosclerosis": '(atherosclerosis[Title] OR atherosclerotic[Title] OR plaque[Title] OR atherosclerosis[Description] OR atherosclerotic plaque[Description])',
    "cad_mi": '("coronary artery disease"[Title] OR "myocardial infarction"[Title] OR "acute coronary syndrome"[Title] OR "coronary artery"[Title] OR "coronary artery disease"[Description])',
    "aaa": '("abdominal aortic aneurysm"[Title] OR "abdominal aortic aneurysm"[Description] OR AAA[Title])',
    "taad": '("thoracic aortic aneurysm"[Title] OR "aortic dissection"[Title] OR "ascending aortic"[Title] OR "thoracic aorta"[Title] OR "aortic aneurysm"[Title] OR "aortic dissection"[Description] OR "thoracic aortic"[Description])',
    "hereditary_aortopathy": '(marfan[Title] OR "loeys-dietz"[Title] OR "ehlers-danlos"[Title] OR bicuspid[Title] OR marfan[Description] OR "loeys-dietz"[Description])',
    "pad_cli": '("peripheral artery disease"[Title] OR "peripheral arterial disease"[Title] OR "critical limb ischemia"[Title] OR "limb ischemia"[Title] OR "peripheral artery disease"[Description] OR "peripheral arterial disease"[Description] OR "critical limb"[Description] OR "arterial occlusive"[Description])',
    "stroke": '(stroke[Title] OR "cerebral ischemia"[Title] OR "ischemic stroke"[Title])',
    "csvd": '("small vessel disease"[Title] OR cadasil[Title] OR "cerebral amyloid angiopathy"[Title] OR "small vessel disease"[Description])',
    "intracranial_aneurysm_avm": '("intracranial aneurysm"[Title] OR "cerebral aneurysm"[Title] OR "arteriovenous malformation"[Title] OR "intracranial aneurysm"[Description])',
    "calcification": '("vascular calcification"[Title] OR "arterial calcification"[Title] OR calcification[Title] OR "vascular calcification"[Description])',
    "hypertension": '(hypertension[Title] OR hypertensive[Title])',
    "pulmonary_vascular": '("pulmonary hypertension"[Title] OR "pulmonary arterial hypertension"[Title] OR "pulmonary hypertension"[Description])',
    "venous": '(varicose[Title] OR "chronic venous"[Title] OR "deep vein thrombosis"[Title] OR "venous thrombosis"[Title] OR vein[Title] OR venous[Title] OR varicose[Description])',
    "microvascular_angina": '("microvascular angina"[Title] OR minoca[Title] OR inoca[Title] OR "coronary microvascular"[Title] OR "coronary microvascular"[Description] OR "microvascular disease"[Title] OR "coronary artery spasm"[Title] OR "vasospastic angina"[Title] OR microvascular[Description] AND coronary[Description])',
    "vasculitis": '(vasculitis[Title] OR takayasu[Title] OR "giant cell arteritis"[Title] OR vasculitis[Description])',
    "restenosis_graft": '(restenosis[Title] OR neointima*[Title] OR "vein graft"[Title] OR "arteriovenous fistula"[Title] OR "in-stent"[Title] OR "vascular access"[Title] OR "intimal hyperplasia"[Title] OR restenosis[Description] OR "arteriovenous fistula"[Description])',
    "diabetic_vascular": '(diabetic[Title] OR diabetes[Title]) AND (vascular[Title] OR vascular[Description] OR arter*[Title] OR arter*[Description] OR endothelial[Title] OR endothelial[Description] OR vessel*[Title] OR vessel*[Description] OR ischemi*[Title] OR ischemi*[Description])',
    "kidney_vascular": '(nephrosclerosis[Title] OR "renal artery"[Title] OR "renal artery stenosis"[Title] OR nephrosclerosis[Description])',
    "radiation": '(radiation[Title] OR irradiation[Title] OR radiotherapy[Title]) AND (vascular[Title] OR vascular[Description] OR arter*[Title] OR arter*[Description] OR endothelial[Title] OR endothelial[Description] OR vessel*[Title] OR vessel*[Description])',
    "portal_hepatic": '("portal hypertension"[Title] OR "portal hypertension"[Description] OR cirrhosis[Title])',
    "scad_fmd": '("spontaneous coronary artery dissection"[Title] OR "fibromuscular dysplasia"[Title] OR "spontaneous coronary artery dissection"[Description] OR "fibromuscular dysplasia"[Description])',
    "vascular_anomalies": '(hemangioma[Title] OR "vascular malformation"[Title] OR "arteriovenous malformation"[Title] OR "venous malformation"[Title] OR "vascular anomalies"[Title] OR "vascular malformation"[Description])',
}


def get(endpoint, **params):
    url = BASE + endpoint + "?" + urllib.parse.urlencode(params)
    for attempt in range(6):
        try:
            with urllib.request.urlopen(url, timeout=90) as r:
                return r.read()
        except Exception as e:
            print("retry", e, file=sys.stderr)
            time.sleep(3 * (attempt + 1))
    raise SystemExit("failed " + url)


def search(term):
    r = json.loads(get("esearch.fcgi", db="gds", term=term, retmode="json", retmax=5000))["esearchresult"]
    return r["count"], r["idlist"]


def summaries(uids):
    out = []
    for i in range(0, len(uids), 200):
        res = json.loads(get("esummary.fcgi", db="gds", id=",".join(uids[i:i + 200]), retmode="json"))["result"]
        for u in res["uids"]:
            d = res[u]
            out.append({"accession": d.get("accession"), "n": int(d.get("n_samples") or 0), "title": d.get("title", ""),
                        "date": d.get("pdat", "")})
    return out


def main():
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    rows, detail = [], {}
    for name, term in DIS.items():
        base = f'"Homo sapiens"[Organism] AND gse[Entry Type] AND ({term})'
        n_all, _ = search(base)
        n_sc, ids = search(f"{base} AND ({SC})")
        ss = summaries(ids) if ids else []
        samples = sorted(ss, key=lambda d: -d["n"])
        rows.append({"disease": name, "human_gse": int(n_all), "sc_gse": int(n_sc),
                     "sc_samples_total": sum(d["n"] for d in ss), "sc_largest": samples[0]["n"] if samples else 0})
        detail[name] = samples
        print("%-28s gse=%5d sc=%4d samples=%5d largest=%s" % (
            name, int(n_all), int(n_sc), sum(d["n"] for d in ss), (str(samples[0]["n"]) + " " + samples[0]["accession"]) if samples else "-"))
        time.sleep(0.4)
    json.dump({"rows": rows, "sc_series": detail}, open(out / "geo_inventory.json", "w"), indent=1, ensure_ascii=False)


if __name__ == "__main__":
    main()
