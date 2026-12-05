/**
 * The command the shell ran, without the `bash -lc "…"` wrapper an Agent adds.
 *
 * Codex runs every command as `/bin/bash -lc <one quoted word>`, quoting inner
 * single quotes by splicing `'"'…'"'` segments, so the raw string is hard to
 * read. The wrapper's single argument is exactly what bash executed. Anything
 * that is not one well-formed word is shown unchanged.
 */
export function displayCommand(command: string): string {
  const wrapped = command.match(/^(?:\/usr)?(?:\/bin\/)?(?:ba|z)?sh\s+-l?c\s+([\s\S]+)$/);
  return (wrapped && shellWord(wrapped[1].trim())) || command;
}

function shellWord(input: string): string | undefined {
  let word = "";
  let index = 0;
  while (index < input.length) {
    const char = input[index];
    if (char === "'") {
      const end = input.indexOf("'", index + 1);
      if (end < 0) return undefined;
      word += input.slice(index + 1, end);
      index = end + 1;
    } else if (char === "\"") {
      index += 1;
      while (index < input.length && input[index] !== "\"") {
        if (input[index] === "\\" && "\"\\$`\n".includes(input[index + 1] ?? "")) {
          word += input[index + 1];
          index += 2;
        } else {
          word += input[index];
          index += 1;
        }
      }
      if (index >= input.length) return undefined;
      index += 1;
    } else if (char === "\\" && index + 1 < input.length) {
      word += input[index + 1];
      index += 2;
    } else if (/\s/.test(char)) {
      return undefined;
    } else {
      word += char;
      index += 1;
    }
  }
  return word;
}
