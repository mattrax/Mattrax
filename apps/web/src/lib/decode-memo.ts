/**
 * Memoise a decoder per input identity.
 *
 * Detail pages read the same query payload from several accessors during one
 * render, and a schema decode allocates a fresh object each time. Caching on
 * the input reference keeps one decode per response without making the cache
 * reactive: TanStack replaces a query payload when it changes, and returns the
 * same reference when structural sharing finds nothing new.
 */
export function memoizeByReference<Input, Output>(
  decode: (input: Input) => Output,
): (input: Input) => Output {
  let seen = false;
  let lastInput: Input;
  let lastOutput: Output;

  return (input) => {
    if (!seen || input !== lastInput) {
      seen = true;
      lastInput = input;
      lastOutput = decode(input);
    }

    return lastOutput;
  };
}
