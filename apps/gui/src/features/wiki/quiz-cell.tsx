import { useEffect, useState } from "react";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { Quiz, QuizOption } from "./cell-kinds";

/** What a learner has chosen: one letter, several letters, or a letter per sub-question. */
type Choice = string | string[] | Record<string, string>;
type Practice = { choice: Choice; submitted: boolean };

const storageKey = (quiz: Quiz) => `wiki-quiz:${quiz._id}`;

function loadPractice(quiz: Quiz): Practice | null {
  try {
    const raw = localStorage.getItem(storageKey(quiz));
    return raw ? (JSON.parse(raw) as Practice) : null;
  } catch {
    return null;
  }
}

const initialChoice = (quiz: Quiz): Choice => (quiz.type === "X" ? [] : quiz.type === "A3" || quiz.type === "B" ? {} : "");

/** The letters that are right for a part of the quiz, by key. */
function parts(quiz: Quiz): { key: string; answer: string }[] {
  if (quiz.type === "A3") return (quiz.subQuizs ?? []).map(sub => ({ key: String(sub.subQuizId), answer: sub.answer }));
  if (quiz.type === "B") return (quiz.questions ?? []).map(question => ({ key: String(question.questionId), answer: question.answer }));
  return [];
}

function answersOf(quiz: Quiz): string[] {
  return Array.isArray(quiz.answer) ? quiz.answer : quiz.answer ? [quiz.answer] : [];
}

export function isCorrect(quiz: Quiz, choice: Choice): boolean {
  if (quiz.type === "X") {
    const given = [...(choice as string[])].sort().join(",");
    return given !== "" && given === answersOf(quiz).slice().sort().join(",");
  }
  if (quiz.type === "A3" || quiz.type === "B") {
    const given = choice as Record<string, string>;
    const all = parts(quiz);
    return all.length > 0 && all.every(part => given[part.key] === part.answer);
  }
  return choice !== "" && choice === quiz.answer;
}

const answered = (quiz: Quiz, choice: Choice): boolean => {
  if (quiz.type === "X") return (choice as string[]).length > 0;
  if (quiz.type === "A3" || quiz.type === "B") return parts(quiz).every(part => Boolean((choice as Record<string, string>)[part.key]));
  return choice !== "";
};

/** An option's text without the letter the collection prefixes it with. */
const stripLetter = (text: string) => text.replace(/^[A-Z]\.\s*/, "");

function Options({ options, picked, correct, revealed, multiple, onPick }: {
  options: QuizOption[];
  picked: string[];
  /** The right letters, once the answer is revealed. */
  correct: string[] | null;
  revealed: boolean;
  multiple?: boolean;
  onPick: (oid: string) => void;
}) {
  return <ul className="m-0 flex list-none flex-col gap-1 p-0" role={multiple ? "group" : "radiogroup"}>
    {options.map(option => {
      const isPicked = picked.includes(option.oid);
      const isRight = correct?.includes(option.oid) ?? false;
      return <li key={option.oid}>
        <button type="button" role={multiple ? "checkbox" : "radio"} aria-checked={isPicked} disabled={revealed}
          data-quiz-option={option.oid} data-state={revealed ? (isRight ? "right" : isPicked ? "wrong" : "idle") : isPicked ? "picked" : "idle"}
          onClick={() => onPick(option.oid)}
          className={cn("flex w-full items-start gap-2 rounded-md border px-3 py-1.5 text-left text-sm transition-colors",
            !revealed && "hover:bg-muted",
            !revealed && isPicked && "border-primary bg-primary/10",
            revealed && isRight && "border-green-600/60 bg-green-600/10",
            revealed && !isRight && isPicked && "border-destructive/60 bg-destructive/10")}>
          <span className="font-medium">{option.oid}.</span><span>{stripLetter(option.text)}</span>
        </button>
      </li>;
    })}
  </ul>;
}

/** One question, answered and graded in the cell. Practice stays in this browser. */
export function QuizView({ quiz }: { quiz: Quiz }) {
  const saved = loadPractice(quiz);
  const [choice, setChoice] = useState<Choice>(saved?.choice ?? initialChoice(quiz));
  const [submitted, setSubmitted] = useState(saved?.submitted ?? false);

  useEffect(() => {
    try {
      localStorage.setItem(storageKey(quiz), JSON.stringify({ choice, submitted } satisfies Practice));
    } catch { /* storage full or disabled: practice is just not kept */ }
  }, [quiz, choice, submitted]);

  const pickIn = (key: string) => (oid: string) => setChoice(current => ({ ...(current as Record<string, string>), [key]: oid }));
  const toggle = (oid: string) => setChoice(current => {
    const list = current as string[];
    return list.includes(oid) ? list.filter(item => item !== oid) : [...list, oid];
  });
  const right = submitted ? isCorrect(quiz, choice) : false;
  const analysis = quiz.analysis ?? {};

  return <div className="flex flex-col gap-3 text-sm" data-quiz-type={quiz.type}>
    <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
      <span className="rounded border px-1.5">{quiz.type}</span>
      {[quiz.class, quiz.unit, ...(quiz.tags ?? [])].filter(Boolean).map(label => <span key={label}>{label}</span>)}
    </div>

    {(quiz.type === "A1" || quiz.type === "A2" || quiz.type === "X") && <>
      <p className="m-0 whitespace-pre-wrap">{quiz.question}</p>
      <Options options={quiz.options ?? []} multiple={quiz.type === "X"}
        picked={quiz.type === "X" ? (choice as string[]) : [choice as string]}
        correct={submitted ? answersOf(quiz) : null} revealed={submitted}
        onPick={oid => (quiz.type === "X" ? toggle(oid) : setChoice(oid))} />
    </>}

    {quiz.type === "A3" && <>
      <p className="m-0 whitespace-pre-wrap">{quiz.mainQuestion}</p>
      {(quiz.subQuizs ?? []).map(sub => <div key={sub.subQuizId} className="flex flex-col gap-2">
        <p className="m-0 font-medium">{sub.subQuizId}. {sub.question}</p>
        <Options options={sub.options} picked={[(choice as Record<string, string>)[String(sub.subQuizId)] ?? ""]}
          correct={submitted ? [sub.answer] : null} revealed={submitted} onPick={pickIn(String(sub.subQuizId))} />
      </div>)}
    </>}

    {quiz.type === "B" && <>
      <Options options={quiz.options ?? []} picked={[]} correct={null} revealed onPick={() => undefined} />
      {(quiz.questions ?? []).map(question => {
        const key = String(question.questionId);
        const given = (choice as Record<string, string>)[key] ?? "";
        return <div key={key} className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 flex-1">{question.questionId}. {question.questionText}</span>
          <div className="flex gap-1" role="radiogroup" aria-label={`陈述 ${key}`}>
            {(quiz.options ?? []).map(option => <button key={option.oid} type="button" role="radio" aria-checked={given === option.oid}
              disabled={submitted} data-quiz-option={option.oid}
              data-state={submitted ? (option.oid === question.answer ? "right" : given === option.oid ? "wrong" : "idle") : given === option.oid ? "picked" : "idle"}
              onClick={() => pickIn(key)(option.oid)}
              className={cn("size-7 rounded-md border text-xs",
                !submitted && given === option.oid && "border-primary bg-primary/10",
                submitted && option.oid === question.answer && "border-green-600/60 bg-green-600/10",
                submitted && option.oid !== question.answer && given === option.oid && "border-destructive/60 bg-destructive/10")}>
              {option.oid}
            </button>)}
          </div>
        </div>;
      })}
    </>}

    <div className="flex items-center gap-2">
      {!submitted
        ? <Button size="sm" disabled={!answered(quiz, choice)} onClick={() => setSubmitted(true)}>提交</Button>
        : <>
          <span data-quiz-result={right ? "right" : "wrong"} className={cn("font-medium", right ? "text-green-600" : "text-destructive")}>
            {right ? "回答正确" : "回答错误"}
          </span>
          <Button size="sm" variant="ghost" onClick={() => { setChoice(initialChoice(quiz)); setSubmitted(false); }}>重做</Button>
        </>}
    </div>

    {submitted && <div className="flex flex-col gap-2 rounded-md border bg-muted/30 p-3" data-quiz-analysis>
      <p className="m-0 font-medium">答案：{quiz.type === "X" ? answersOf(quiz).join("、")
        : parts(quiz).length ? parts(quiz).map(part => `${part.key} ${part.answer}`).join("、") : quiz.answer}</p>
      {analysis.point && <p className="m-0 whitespace-pre-wrap"><b>要点　</b>{analysis.point}</p>}
      {analysis.discuss && <p className="m-0 whitespace-pre-wrap"><b>解析　</b>{analysis.discuss}</p>}
      {analysis.ai_analysis && <p className="m-0 whitespace-pre-wrap"><b>AI 分析　</b>{analysis.ai_analysis}</p>}
    </div>}
  </div>;
}

/** Parse pasted JSON into questions: one question or a list. Throws a readable error. */
export function parseQuizzes(text: string): Quiz[] {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw new Error("不是有效的 JSON");
  }
  const items = Array.isArray(value) ? value : [value];
  if (items.length === 0) throw new Error("没有题目");
  return items.map((item, at) => {
    const quiz = item as Partial<Quiz> | null;
    if (!quiz || typeof quiz !== "object" || !["A1", "A2", "A3", "X", "B"].includes(String(quiz.type))) {
      throw new Error(`第 ${at + 1} 项不是题目：type 需要是 A1、A2、A3、X 或 B`);
    }
    if (!quiz._id || !String(quiz._id).trim()) throw new Error(`第 ${at + 1} 项缺少 _id`);
    return quiz as Quiz;
  });
}

function QuizOptionFields({ options, onChange }: { options: QuizOption[]; onChange: (options: QuizOption[]) => void }) {
  return <div className="space-y-2">
    {options.map((option, index) => (
      <div className="flex gap-2" key={index}>
        <Input className="w-16" aria-label={`选项 ${index + 1} 编号`} value={option.oid}
          onChange={(event) => onChange(options.map((item, at) => at === index ? { ...item, oid: event.target.value } : item))} />
        <Input aria-label={`选项 ${index + 1} 内容`} value={option.text}
          onChange={(event) => onChange(options.map((item, at) => at === index ? { ...item, text: event.target.value } : item))} />
        <Button type="button" variant="outline" onClick={() => onChange(options.filter((_, at) => at !== index))}>移除选项</Button>
      </div>
    ))}
    <Button type="button" size="sm" variant="outline" onClick={() => {
      const oid = [..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"].find((letter) => !options.some((option) => option.oid === letter));
      onChange([...options, { oid: oid ?? "", text: "" }]);
    }}>添加选项</Button>
  </div>;
}

function QuizAnswerSelect({ label, options, value, onChange }: {
  label: string;
  options: QuizOption[];
  value: string;
  onChange: (value: string) => void;
}) {
  return <label className="grid gap-1">
    <span>{label}</span>
    <select className="rounded border bg-background px-2 py-1" value={value} onChange={(event) => onChange(event.target.value)}>
      <option value="">选择正确选项</option>
      {value && !options.some((option) => option.oid === value) && <option value={value}>{value}</option>}
      {options.map((option, index) => <option key={index} value={option.oid}>{option.oid}. {stripLetter(option.text)}</option>)}
    </select>
  </label>;
}

function QuizFieldsEditor({ initialQuiz, saving, onCancel, onSave }: QuizEditorProps) {
  const [quiz, setQuiz] = useState<Quiz>(() => initialQuiz ?? { _id: crypto.randomUUID(), type: "A1" });
  const [error, setError] = useState("");
  const options = quiz.options ?? [];
  const subQuizs = quiz.subQuizs ?? [];
  const questions = quiz.questions ?? [];
  const change = (patch: Partial<Quiz>) => {
    setQuiz((current) => ({ ...current, ...patch }));
    setError("");
  };

  return <form className="space-y-3 text-sm" onSubmit={async (event) => {
    event.preventDefault();
    if (saving) return;
    try {
      await onSave([quiz]);
    } catch (cause) {
      setError((cause as Error).message);
    }
  }}>
    <label className="flex items-center gap-2">
      题型
      <select aria-label="题型" className="rounded border bg-background px-2 py-1" value={quiz.type}
        onChange={(event) => {
          const type = event.target.value as Quiz["type"];
          const answer = answersOf(quiz);
          change({ type, answer: type === "X" ? answer : answer[0] ?? "" });
        }}>
        {["A1", "A2", "A3", "X", "B"].map((type) => <option key={type}>{type}</option>)}
      </select>
    </label>
    {quiz.type !== "B" && <label className="block space-y-1">
      <span>题干</span>
      <Textarea aria-label="题干" value={(quiz.type === "A3" ? quiz.mainQuestion : quiz.question) ?? ""}
        onChange={(event) => change(quiz.type === "A3" ? { mainQuestion: event.target.value } : { question: event.target.value })} />
    </label>}
    {quiz.type !== "A3" && <QuizOptionFields options={options} onChange={(next) => change({ options: next })} />}
    {quiz.type === "A3" ? (
      <div className="space-y-2">
        {subQuizs.map((sub, index) => {
          const update = (patch: Partial<typeof sub>) => change({ subQuizs: subQuizs.map((item, at) => at === index ? { ...item, ...patch } : item) });
          return <fieldset className="space-y-2 rounded border p-2" key={sub.subQuizId}>
            <legend>子题 {index + 1}</legend>
            <Textarea aria-label={`子题 ${index + 1} 题干`} value={sub.question} onChange={(event) => update({ question: event.target.value })} />
            <QuizOptionFields options={sub.options} onChange={(next) => update({ options: next })} />
            <QuizAnswerSelect label={`子题 ${index + 1} 答案`} options={sub.options} value={sub.answer} onChange={(answer) => update({ answer })} />
            <Button type="button" size="sm" variant="outline" onClick={() => change({ subQuizs: subQuizs.filter((_, at) => at !== index) })}>移除子题</Button>
          </fieldset>;
        })}
        <Button type="button" size="sm" variant="outline" onClick={() => change({
          subQuizs: [...subQuizs, { subQuizId: Math.max(0, ...subQuizs.map((item) => item.subQuizId)) + 1, question: "", options: [], answer: "" }],
        })}>添加子题</Button>
      </div>
    ) : quiz.type === "B" ? (
      <div className="space-y-2">
        {questions.map((question, index) => {
          const update = (patch: Partial<typeof question>) => change({ questions: questions.map((item, at) => at === index ? { ...item, ...patch } : item) });
          return <fieldset className="space-y-2 rounded border p-2" key={question.questionId}>
            <legend>配伍题 {index + 1}</legend>
            <Textarea aria-label={`配伍题 ${index + 1} 题干`} value={question.questionText} onChange={(event) => update({ questionText: event.target.value })} />
            <QuizAnswerSelect label={`配伍题 ${index + 1} 答案`} options={options} value={question.answer} onChange={(answer) => update({ answer })} />
            <Button type="button" size="sm" variant="outline" onClick={() => change({ questions: questions.filter((_, at) => at !== index) })}>移除配伍题</Button>
          </fieldset>;
        })}
        <Button type="button" size="sm" variant="outline" onClick={() => change({
          questions: [...questions, { questionId: Math.max(0, ...questions.map((item) => item.questionId)) + 1, questionText: "", answer: "" }],
        })}>添加配伍题</Button>
      </div>
    ) : quiz.type === "X" ? (
      <div role="group" aria-label="正确答案" className="flex flex-wrap gap-3">
        {options.map(({ oid }, index) => <label className="flex items-center gap-1" key={index}>
          <input type="checkbox" checked={answersOf(quiz).includes(oid)} onChange={(event) => {
            const answer = answersOf(quiz);
            change({ answer: event.target.checked ? [...answer, oid] : answer.filter((value) => value !== oid) });
          }} />{oid}
        </label>)}
      </div>
    ) : (
      <QuizAnswerSelect label="正确答案" options={options} value={answersOf(quiz)[0] ?? ""}
        onChange={(answer) => change({ answer })} />
    )}
    <details className="space-y-2">
      <summary className="cursor-pointer">答案解析</summary>
      {([["point", "要点"], ["discuss", "解析"], ["ai_analysis", "AI 分析"]] as const).map(([key, label]) => (
        <label key={key} className="block space-y-1">
          <span>{label}</span>
          <Textarea value={quiz.analysis?.[key] ?? ""}
            onChange={(event) => change({ analysis: { ...quiz.analysis, [key]: event.target.value } })} />
        </label>
      ))}
    </details>
    {error && <p role="alert" className="text-destructive">{error}</p>}
    <div className="flex justify-end gap-2 border-t pt-2">
      <Button type="button" size="sm" variant="ghost" disabled={saving} onClick={onCancel}>取消</Button>
      <Button type="submit" size="sm" disabled={saving}>保存 cell</Button>
    </div>
  </form>;
}

type QuizEditorProps = {
  initialQuiz?: Quiz | null;
  saving?: boolean;
  onCancel: () => void;
  onSave: (quizzes: Quiz[]) => Promise<boolean> | void;
};

export function QuizCellEditor({ single, ...props }: QuizEditorProps & { single?: boolean }) {
  return single ? <QuizFieldsEditor {...props} /> : <QuizJsonEditor {...props} />;
}

function QuizJsonEditor({ initialQuiz, saving, onCancel, onSave }: QuizEditorProps) {
  const [text, setText] = useState(() => initialQuiz ? JSON.stringify(initialQuiz, null, 2) : "");
  const [error, setError] = useState("");
  const submit = async () => {
    try {
      const quizzes = parseQuizzes(text);
      await onSave(quizzes);
    } catch (cause) {
      setError((cause as Error).message);
    }
  };
  return <div className="flex flex-col gap-2 text-sm">
    <p className="m-0 text-xs text-muted-foreground">粘贴 MedQuiz 格式的题目 JSON。可以是一道题，也可以是一组，多道题会自动拆为独立 cell。</p>
    <textarea aria-label="题目 JSON" autoFocus value={text}
      placeholder='{"_id": "...", "type": "A1", "question": "...", "options": [{"oid": "A", "text": "A. ..."}], "answer": "A"}'
      onChange={event => { setText(event.target.value); setError(""); }}
      className="min-h-48 w-full rounded-md border bg-background p-2 font-mono text-xs" spellCheck={false} />
    {error && <p role="alert" className="m-0 text-xs text-destructive">{error}</p>}
    <div className="flex justify-end gap-2 border-t pt-2">
      <Button size="sm" variant="ghost" disabled={saving} onClick={onCancel}>取消</Button>
      <Button size="sm" disabled={saving || !text.trim()} onClick={() => void submit()}>保存 cell</Button>
    </div>
  </div>;
}
