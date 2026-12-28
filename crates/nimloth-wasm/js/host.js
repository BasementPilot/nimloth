// What the module asks for while it answers a request (src/host.rs): pieces of
// documents and results (ADR 0032), and the results of functions (ADR 0035).

import { decode, encode } from "./wire.js";

/** So many errors of functions are kept to be the cause of others. */
const MAX_FAILURES = 1000;
/** What the strings of an error cannot have: half of a surrogate pair, and control characters. */
const UNKNOWN = /[\p{Surrogate}\0-\x08\x0B\x0C\x0E-\x1F\uFFFE\uFFFF]/gu;

/** The text of what has been thrown, which can be anything. */
function reason(error) {
  for (const text of [() => error?.message ?? error, () => error]) {
    try {
      return String(text()).replace(UNKNOWN, "\uFFFD");
    } catch {
      // It has no text, or its own methods throw as well.
    }
  }
  return "something without a text was thrown";
}

/** What an error of Nimloth says, or `null` for others. */
function own(error) {
  try {
    if (error?.name !== "NimlothError" || typeof error.code !== "string") return null;
    return { error: reason(error.reason), code: error.code, namespace: error.namespace };
  } catch {
    return null;
  }
}

/** Answers the questions of one request. */
export class Host {
  #waits;
  #wrong;
  #calls;
  /** What sources and places for results have thrown, with the texts that the module got. */
  broken = [];
  /** What functions have thrown, by number. */
  failures = [];

  /**
   * @param {Calls | null} calls what answers calls of functions
   * @param {boolean} waits whether promises are possible
   * @param {(reason: string) => Error} wrong
   */
  constructor(calls, waits, wrong) {
    this.#calls = calls;
    this.#waits = waits;
    this.#wrong = wrong;
  }

  /** The answer to a message, now. */
  answer(message) {
    const work = this.#answer(message);
    let step = work.next();
    while (!step.done) {
      if (typeof step.value?.then === "function") {
        // Nobody will wait for it.
        step.value.then(undefined, () => {});
        step = work.throw(this.#wrong("promises and web streams need 'streamAsync'"));
      } else {
        step = work.next(step.value);
      }
    }
    return step.value;
  }

  /** The same, and what it needs may take time. */
  async answerLater(message) {
    const work = this.#answer(message);
    let step = work.next();
    while (!step.done) {
      let value;
      try {
        value = await step.value;
      } catch (error) {
        step = work.throw(error);
        continue;
      }
      step = work.next(value);
    }
    return step.value;
  }

  /** Yields what may be a promise. */
  *#answer(message) {
    const { do: what, number, value } = decode(message);
    try {
      return encode({ ok: what === "call" ? yield* this.#call(value) : yield* this.perform(what, number, value) });
    } catch (error) {
      const answer = { error: reason(error) };
      if (what !== "call") {
        if (what !== "leave" && this.broken.length < MAX_FAILURES) this.broken.push({ error, text: answer.error });
        return encode(answer);
      }
      if (this.failures.length < MAX_FAILURES) {
        this.failures.push(error);
        answer.failure = this.failures.length - 1;
      }
      return encode({ ...answer, ...own(error) });
    }
  }

  *#call({ name, arguments: values }) {
    return this.#calls.result(yield this.#calls.call(name, values));
  }

  /** Does what the module wants, but for calls. */
  *perform(what) {
    throw new TypeError(`there is no operation '${what}'`);
  }

  /** Lets go of what a failure has left open. Returns promises of that. */
  abandon() {
    return [];
  }
}

/** The functions that a program declares, and those that answer by default. */
export class Functions {
  /** Objects for the request. */
  declarations = [];
  /** By expanded name and number of parameters. */
  #known = new Map();
  /** The expanded names by those that the program was compiled with. */
  #names = new Map();
  #wrong;

  /**
   * @param {[string, unknown][]} entries names with declarations
   * @param {(name: string) => string} expanded
   * @param {(reason: string) => Error} wrong
   */
  constructor(entries, expanded, wrong) {
    this.#wrong = wrong;
    for (const [text, value] of entries) {
      const name = expanded(text);
      this.#names.set(text, name);
      this.#names.set(name, name);
      for (const declaration of Array.isArray(value) ? value : [value]) this.#declare(text, name, declaration);
    }
  }

  #declare(text, name, declaration) {
    if (declaration === null || typeof declaration !== "object") {
      throw this.#wrong(`the function '${text}' needs an object with 'parameters' and 'result'`);
    }
    const { parameters = [], result = "item()*", call = null, ...rest } = declaration;
    const [unknown] = Object.keys(rest);
    if (unknown !== undefined) throw this.#wrong(`the function '${text}' has no option '${unknown}'`);
    if (call !== null && typeof call !== "function") throw this.#wrong(`'call' of '${text}' must be a function`);
    if (!Array.isArray(parameters) || ![...parameters, result].every((type) => typeof type === "string")) {
      throw this.#wrong(`'parameters' of '${text}' must be an array of types, and 'result' a type`);
    }
    this.declarations.push({ name, parameters, result });
    // Where a type permits several items, the function gets an array.
    const many = parameters.map((type) => /[*+]\s*$/.test(type));
    this.#known.set(`${name}#${parameters.length}`, { many, call });
  }

  /** The answers of one run: a map of functions by name and number of parameters. */
  answers(entries) {
    const answers = new Map(this.#known);
    for (const [text, call] of entries) {
      if (typeof call !== "function") throw this.#wrong(`the option 'functions' needs a function for '${text}'`);
      const name = this.#names.get(text);
      if (name === undefined) throw this.#wrong(`the program does not declare the function '${text}'`);
      for (const [key, known] of this.#known) {
        if (key.startsWith(`${name}#`)) answers.set(key, { ...known, call });
      }
    }
    return answers;
  }
}

/** Calls the functions of one run. */
export class Calls {
  #answers;
  #items;
  #sequence;
  #absent;

  /**
   * @param {Map} answers
   * @param {(wire: unknown[]) => unknown[]} items
   * @param {(value: unknown) => unknown[]} sequence
   * @param {(name: string) => Error} absent
   */
  constructor(answers, items, sequence, absent) {
    this.#answers = answers;
    this.#items = items;
    this.#sequence = sequence;
    this.#absent = absent;
  }

  call(name, values) {
    const { many, call } = this.#answers.get(`${name}#${values.length}`) ?? {};
    if (!call) throw this.#absent(name);
    return call(...values.map((value, i) => (many[i] ? this.#items(value) : (this.#items(value)[0] ?? null))));
  }

  result(value) {
    return this.#sequence(value);
  }
}
