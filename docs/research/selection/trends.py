import json, sys, time, urllib.parse, urllib.request
BASE = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/"
SC = '("single cell"[tiab] OR "single-cell"[tiab] OR "single nucleus"[tiab] OR "single-nucleus"[tiab] OR snRNA[tiab] OR scRNA[tiab] OR "spatial transcriptom*"[tiab] OR "single-cell"[MeSH Terms])'
Q = {
 "varicose/CVI": '("varicose"[tiab] OR "chronic venous insufficiency"[tiab] OR "chronic venous disease"[tiab] OR "venous reflux"[tiab] OR "varicose veins"[MeSH Terms] OR "venous insufficiency"[MeSH Terms])',
 "venous leg ulcer": '("venous leg ulcer*"[tiab] OR "venous ulcer*"[tiab] OR "stasis ulcer*"[tiab])',
 "deep vein thrombosis / PTS": '("deep vein thrombosis"[tiab] OR "deep venous thrombosis"[tiab] OR "post-thrombotic syndrome"[tiab] OR "venous thrombosis"[MeSH Terms])',
 "CTEPH": '("chronic thromboembolic pulmonary hypertension"[tiab] OR CTEPH[tiab] OR "chronic thromboembolic"[tiab])',
 "PAD": '("peripheral artery disease"[tiab] OR "peripheral arterial disease"[tiab] OR "peripheral vascular disease"[MeSH Terms] OR "lower extremity arterial disease"[tiab])',
 "critical limb ischemia": '("critical limb ischemia"[tiab] OR "critical limb ischaemia"[tiab] OR "chronic limb-threatening ischemia"[tiab] OR CLI[tiab])',
 "in-stent restenosis": '("in-stent restenosis"[tiab] OR "in stent restenosis"[tiab] OR "restenosis"[MeSH Terms])',
 "dialysis access AVF": '("arteriovenous fistula"[tiab] OR "arteriovenous access"[tiab] OR "vascular access"[tiab] OR "dialysis access"[tiab])',
 "vascular calcification": '("vascular calcification"[tiab] OR "arterial calcification"[tiab] OR "vascular calcification"[MeSH Terms] OR "calciphylaxis"[tiab])',
 "intracranial atherosclerosis": '("intracranial atherosclerosis"[tiab] OR "intracranial atherosclerotic"[tiab] OR "intracranial arterial stenosis"[tiab])',
 "moyamoya": '(moyamoya[tiab] OR "moyamoya disease"[MeSH Terms])',
 "takayasu": '(takayasu[tiab] OR "Takayasu arteritis"[MeSH Terms])',
 "giant cell arteritis": '("giant cell arteritis"[tiab] OR "giant cell arteritis"[MeSH Terms] OR "temporal arteritis"[tiab])',
 "SCAD": '("spontaneous coronary artery dissection"[tiab] OR SCAD[tiab])',
 "FMD": '("fibromuscular dysplasia"[tiab] OR "fibromuscular dysplasia"[MeSH Terms])',
 "carotid web": '("carotid web"[tiab] OR "carotid webs"[tiab])',
 "portal hypertension (vascular)": '("portal hypertension"[ti] OR "portosystemic"[ti] OR "splanchnic"[ti])',
 "Buerger / TAO": '("thromboangiitis obliterans"[tiab] OR "Buerger*"[tiab] OR "thromboangiitis obliterans"[MeSH Terms])',
 "AAA": '("abdominal aortic aneurysm"[tiab] OR "aortic aneurysm, abdominal"[MeSH Terms])',
 "atherosclerosis (title)": '("atherosclerosis"[ti] OR "atherosclerotic"[ti] OR "Atherosclerosis"[MeSH Terms])',
 "vascular aging": '("vascular aging"[tiab] OR "vascular ageing"[tiab] OR "vascular senescence"[tiab] OR "arterial aging"[tiab] OR "arterial ageing"[tiab])',
}
def count(term):
    url = BASE + "esearch.fcgi?" + urllib.parse.urlencode({"db": "pubmed", "term": term, "retmode": "json", "retmax": 1})
    for a in range(5):
        try:
            with urllib.request.urlopen(url, timeout=60) as r:
                return int(json.loads(r.read())["esearchresult"]["count"])
        except Exception as e:
            time.sleep(3 * (a + 1))
    return -1
print("%-34s %s" % ("", " ".join(" %4d" % y for y in range(2019, 2027))))
for k, q in Q.items():
    print("%-34s %s" % (k + " x single-cell", " ".join("%5d" % count(f"({q}) AND {SC} AND {y}[dp]") for y in range(2019, 2027))))
    time.sleep(0.4)
