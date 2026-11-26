"""PubMed corpus for the vascular topic-selection run. Stdlib only.

Usage: python fetch_vasc.py out.json
Corpus: single-cell/spatial methods (tiab or MeSH) AND a vascular word in the title.
"""
import json, sys, time, urllib.parse, urllib.request, xml.etree.ElementTree as ET
from pathlib import Path

OUT = Path(sys.argv[1])
BASE = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/"
SC = ('("single cell"[tiab] OR "single-cell"[tiab] OR "single nucleus"[tiab] OR "single-nucleus"[tiab]'
      ' OR snRNA[tiab] OR scRNA[tiab] OR "spatial transcriptom*"[tiab] OR "single-cell"[MeSH Terms])')
VASC_TI = ('("vascular*"[ti] OR "vasculature"[ti] OR "athero*"[ti] OR "aneurysm*"[ti] OR "aort*"[ti]'
           ' OR "arter*"[ti] OR "vessel*"[ti] OR "venous"[ti] OR "vein"[ti] OR "veins"[ti] OR "capillar*"[ti]'
           ' OR "endothelial*"[ti] OR "pericyte*"[ti] OR "ischemi*"[ti] OR "ischaemi*"[ti])')
Q = f"{SC} AND {VASC_TI}"
YEARS = [str(y) for y in range(2014, 2027)]


def get(endpoint, **params):
    url = BASE + endpoint + "?" + urllib.parse.urlencode(params)
    for attempt in range(6):
        try:
            with urllib.request.urlopen(url, timeout=90) as r:
                return r.read()
        except Exception as e:
            print("retry", endpoint, e, file=sys.stderr)
            time.sleep(3 * (attempt + 1))
    raise SystemExit("failed " + url)


def text(el):
    return "".join(el.itertext()) if el is not None else ""


rows, seen = [], set()
for y in YEARS:
    res = json.loads(get("esearch.fcgi", db="pubmed", term=f"{Q} AND {y}[dp]", retmode="json", retmax=10000))
    ids = res["esearchresult"]["idlist"]
    for i in range(0, len(ids), 200):
        xml = get("efetch.fcgi", db="pubmed", id=",".join(ids[i:i + 200]), retmode="xml")
        for art in ET.fromstring(xml).findall(".//PubmedArticle"):
            pmid = text(art.find(".//MedlineCitation/PMID"))
            if pmid in seen:
                continue
            seen.add(pmid)
            pd = art.find(".//Journal/JournalIssue/PubDate")
            year = text(pd.find("Year")) if pd is not None else ""
            if not year and pd is not None and pd.find("MedlineDate") is not None:
                year = text(pd.find("MedlineDate"))[:4]
            rows.append({
                "pmid": pmid, "year": year,
                "title": text(art.find(".//ArticleTitle")),
                "abstract": " ".join(text(a) for a in art.findall(".//Abstract/AbstractText")),
                "mesh": "; ".join(text(d.find("DescriptorName")) for d in art.findall(".//MeshHeading")),
                "keywords": "; ".join(text(k) for k in art.findall(".//Keyword")),
                "pubtypes": "; ".join(text(p) for p in art.findall(".//PublicationType")),
                "journal": text(art.find(".//Journal/Title")),
            })
        time.sleep(0.4)
    print(y, len(ids), file=sys.stderr)
OUT.write_text(json.dumps({"query": Q, "records": rows}, ensure_ascii=False))
print(len(rows), "records ->", OUT)
