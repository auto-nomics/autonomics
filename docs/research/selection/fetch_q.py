import json, sys, time, urllib.parse, urllib.request, xml.etree.ElementTree as ET
BASE = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/"
def get(e, **p):
    for a in range(5):
        try:
            with urllib.request.urlopen(BASE + e + "?" + urllib.parse.urlencode(p), timeout=90) as r: return r.read()
        except Exception: time.sleep(3 * (a + 1))
    raise SystemExit("fail")
def t(el): return "".join(el.itertext()) if el is not None else ""
q = sys.argv[1]; out = []
ids = json.loads(get("esearch.fcgi", db="pubmed", term=q, retmode="json", retmax=500))["esearchresult"]["idlist"]
for i in range(0, len(ids), 200):
    for a in ET.fromstring(get("efetch.fcgi", db="pubmed", id=",".join(ids[i:i+200]), retmode="xml")).findall(".//PubmedArticle"):
        pd = a.find(".//Journal/JournalIssue/PubDate")
        y = t(pd.find("Year")) if pd is not None else t(pd.find("MedlineDate"))[:4] if pd is not None else ""
        out.append({"pmid": t(a.find(".//MedlineCitation/PMID")), "year": y, "title": t(a.find(".//ArticleTitle")),
                    "abs": " ".join(t(x) for x in a.findall(".//Abstract/AbstractText")),
                    "pt": "; ".join(t(p) for p in a.findall(".//PublicationType")), "journal": t(a.find(".//Journal/Title"))})
    time.sleep(0.4)
json.dump(out, open(sys.argv[2], "w"), ensure_ascii=False); print(len(out), "records")
