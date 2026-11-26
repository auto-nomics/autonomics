"""Fetch one PubMed slice via E-utilities (esearch by year, then efetch XML). Stdlib only."""
import json, sys, time, urllib.parse, urllib.request, xml.etree.ElementTree as ET
from pathlib import Path

OUT = Path(sys.argv[1])
BASE = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/"
Q = ('(("single cell"[tiab] OR "single-cell"[tiab] OR "single nucleus"[tiab] OR "single-nucleus"[tiab]'
     ' OR "single-cell"[MeSH Terms] OR snRNA[tiab] OR scRNA[tiab])'
     ' AND ("Alzheimer*"[tiab] OR "Alzheimer Disease"[MeSH Terms]))')
YEARS = [str(y) for y in range(1990, 2027)]

def get(endpoint, **params):
    url = BASE + endpoint + "?" + urllib.parse.urlencode(params)
    for attempt in range(5):
        try:
            with urllib.request.urlopen(url, timeout=60) as r:
                return r.read()
        except Exception as e:
            print("retry", endpoint, e, file=sys.stderr); time.sleep(2 * (attempt + 1))
    raise SystemExit("failed " + url)

def text(el):
    return "".join(el.itertext()) if el is not None else ""

rows, pmids = [], set()
for y in YEARS:
    res = json.loads(get("esearch.fcgi", db="pubmed", term=f"{Q} AND {y}[dp]", retmode="json", retmax=10000))
    ids = res["esearchresult"]["idlist"]
    print(y, len(ids), file=sys.stderr)
    for i in range(0, len(ids), 200):
        xml = get("efetch.fcgi", db="pubmed", id=",".join(ids[i:i+200]), retmode="xml")
        for art in ET.fromstring(xml).findall(".//PubmedArticle"):
            pmid = text(art.find(".//MedlineCitation/PMID"))
            if pmid in pmids: continue
            pmids.add(pmid)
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
            })
        time.sleep(0.4)
OUT.write_text(json.dumps(rows, ensure_ascii=False))
print(len(rows), "records ->", OUT)
