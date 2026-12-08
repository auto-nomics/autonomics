import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Columns2, History } from "lucide-react";
import { Checkbox } from "@/components/ui/checkbox";
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover";
import { Separator } from "@/components/ui/separator";
import { Button } from "@/components/ui/button";

export function readQueryHistory(key = "autonomics.bib.searchHistory.v1"): string[] {
  try { const value=JSON.parse(localStorage.getItem(key)??"[]");return Array.isArray(value)?value.filter((item):item is string=>typeof item==="string"&&item.length<=16384).slice(0,20):[]; } catch {return [];}
}
export function useQueryHistory(key = "autonomics.bib.searchHistory.v1") {
  const [history,setHistory]=useState(()=>readQueryHistory(key));
  useEffect(()=>{try{localStorage.setItem(key,JSON.stringify(history));}catch{/* Optional history storage. */}},[history,key]);
  return {history,record:(text:string)=>{const query=text.trim();if(query)setHistory(current=>current[0]===query?current:[query,...current.filter(item=>item!==query)].slice(0,20));},clear:()=>setHistory([])};
}
export function SearchAssist({ history,onPick,onClear,topic = false }: { history:string[];onPick:(query:string)=>void;onClear:()=>void;topic?:boolean }) {
  const { t } = useTranslation("bibliography");
  const [open, setOpen] = useState(false);
  const pick = (query: string) => {
    setOpen(false);
    onPick(query);
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger render={<Button size="icon-sm" variant="ghost" aria-label={t("searchAssist.tools")} title={t("searchAssist.tools")} />}>
        <History />
      </PopoverTrigger>
      <PopoverContent align="end" className="max-h-[70vh] w-80 max-w-[85vw] overflow-auto">
        <PopoverTitle>{t("searchAssist.recent")}</PopoverTitle>
        {!history.length && <p className="text-muted-foreground">{t("searchAssist.recentEmpty")}</p>}
        {history.length > 0 && <>
          <div className="flex max-h-40 flex-col gap-0.5 overflow-auto">
            {history.map(query => (
              <Button key={query} size="sm" variant="ghost" className="shrink-0 justify-start" title={query} onClick={() => pick(query)}>
                <span className="truncate">{query}</span>
              </Button>
            ))}
          </div>
          <Button size="xs" variant="ghost" className="self-start" onClick={onClear}>{t("searchAssist.clearHistory")}</Button>
        </>}
        <Separator />
        <p className="font-medium">{t("searchAssist.help")}</p>
        <div className="flex flex-col gap-2 text-xs text-muted-foreground">
          {topic ? <>
            <p>{t("searchAssist.topicHelp1")}</p>
            <p>{t("searchAssist.topicHelp2")}</p>
            <p>{t("searchAssist.topicHelp3")}</p>
          </> : <>
            <p>{t("searchAssist.help1")}</p>
            <p><code>title:</code> · <code>author:</code> · <code>journal:</code> · <code>year:</code> · <code>tag:</code> · <code>fulltext:</code> · <code>note:</code></p>
            <Button size="xs" variant="outline" className="self-start" onClick={() => pick('title:"gene editing" AND year:2020..2026')}>{t("searchAssist.tryExample")}</Button>
            <p>{t("searchAssist.help2")}</p>
          </>}
          <p>{t("searchAssist.keys")}</p>
        </div>
      </PopoverContent>
    </Popover>
  );
}

export type ResultColumns = {creator:boolean;year:boolean;journal:boolean;files:boolean};
export function readResultColumns():ResultColumns {
  const fallback={creator:true,year:true,journal:false,files:true};
  try{const value=JSON.parse(localStorage.getItem("autonomics.bib.columns.v1")??"null");return value?Object.fromEntries(Object.entries(fallback).map(([key,enabled])=>[key,typeof value[key]==="boolean"?value[key]:enabled])) as ResultColumns:fallback;}catch{return fallback;}
}
export function ColumnsPicker({columns,onChange,snippets,onSnippets}:{columns:ResultColumns;onChange:(value:ResultColumns)=>void;snippets:boolean;onSnippets:(value:boolean)=>void}) {
  const { t } = useTranslation("bibliography");
  return (
    <Popover>
      <PopoverTrigger render={<Button size="sm" variant="ghost" />}>
        <Columns2 data-icon="inline-start" />{t("searchAssist.view")}
      </PopoverTrigger>
      <PopoverContent align="end" className="w-48">
        <PopoverTitle>{t("searchAssist.view")}</PopoverTitle>
        <label className="flex items-center gap-2">
          <Checkbox aria-label={t("searchAssist.showSnippets")} checked={snippets} onCheckedChange={onSnippets} />
          {t("searchAssist.showSnippets")}
        </label>
        <Separator />
        {(["creator", "year", "journal", "files"] as const).map(key => (
          <label key={key} className="flex items-center gap-2">
            <Checkbox aria-label={t(`searchAssist.column_${key}`)} checked={columns[key]} onCheckedChange={checked => onChange({ ...columns, [key]: checked })} />
            {t(`searchAssist.column_${key}`)}
          </label>
        ))}
      </PopoverContent>
    </Popover>
  );
}
