export type Expression = (variables: ReadonlyMap<string, number>) => number;

const constants = new Map([["pi", Math.PI], ["tau", 2 * Math.PI], ["e", Math.E]]);
const functions = new Map<string, (value: number) => number>([
  ["sin", Math.sin], ["cos", Math.cos], ["tan", Math.tan],
  ["asin", Math.asin], ["acos", Math.acos], ["atan", Math.atan],
  ["sqrt", Math.sqrt], ["abs", Math.abs], ["exp", Math.exp],
  ["ln", Math.log], ["log10", Math.log10], ["floor", Math.floor], ["ceil", Math.ceil],
]);
const numberPattern = /(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?/;
const tokenPattern = new RegExp(`^${numberPattern.source}|^[a-zA-Z][a-zA-Z0-9_]*|^[+*/^()-]`);

export function isReservedVariable(name: string): boolean {
  return name === "x" || name === "t" || constants.has(name) || functions.has(name);
}

const operators = new Map<string, { precedence: number; calculate: (left: number, right: number) => number }>([
  ["+", { precedence: 1, calculate: (left, right) => left + right }],
  ["-", { precedence: 1, calculate: (left, right) => left - right }],
  ["*", { precedence: 2, calculate: (left, right) => left * right }],
  ["/", { precedence: 2, calculate: (left, right) => left / right }],
  ["^", { precedence: 4, calculate: (left, right) => left ** right }],
]);

export function compileExpression(source: string, variables: ReadonlySet<string>): Expression | undefined {
  if (source.length > 256) return;
  let remaining = source.trimStart();
  let token = "";
  const advance = () => {
    token = remaining.match(tokenPattern)?.[0] ?? "";
    if (!token && remaining) throw new Error("Invalid token");
    remaining = remaining.slice(token.length).trimStart();
    return token;
  };
  const take = (expected: string) => {
    if (token !== expected) throw new Error("Unexpected token");
    advance();
  };

  // Unary signs bind below powers, so -x^2 = -(x^2) and 2^-3 is valid.
  const atom = (): Expression => {
    const current = token;
    if (!current) throw new Error("Missing operand");
    advance();
    if (current === "+" || current === "-") {
      const operand = expression(3);
      return current === "+" ? operand : values => -operand(values);
    }
    if (current === "(") {
      const inner = expression(1);
      take(")");
      return inner;
    }
    const fn = functions.get(current);
    if (fn) {
      take("(");
      const argument = expression(1);
      take(")");
      return values => fn(argument(values));
    }
    if (variables.has(current)) return values => values.get(current)!;
    const value = constants.get(current) ?? Number(current);
    if (Number.isFinite(value)) return () => value;
    throw new Error("Unknown symbol");
  };
  const expression = (minPrecedence: number): Expression => {
    let left = atom();
    let operator = operators.get(token);
    while (operator && operator.precedence >= minPrecedence) {
      const previous = left;
      const { calculate, precedence } = operator;
      const rightAssociative = token === "^";
      advance();
      const right = expression(rightAssociative ? precedence : precedence + 1);
      left = values => calculate(previous(values), right(values));
      operator = operators.get(token);
    }
    return left;
  };

  try {
    advance();
    const result = expression(1);
    return token === "" ? result : undefined;
  } catch {
    return undefined;
  }
}
