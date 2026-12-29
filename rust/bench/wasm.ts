// SPDX-License-Identifier: Apache-2.0

// Exercise the shipped byte-buffer ABI without depending on the parked JavaScript engine API.
type WasmCall = (...arguments_: number[]) => number;

function isCall(value: WebAssembly.Instance["exports"][string] | undefined): value is WasmCall {
  // Rust's generated C exports take and return i32; this narrows the host's untyped export table.
  return typeof value === "function";
}

function linearMemory(exports: WebAssembly.Instance["exports"]): WebAssembly.Memory {
  const memory = exports.memory;
  if (!(memory instanceof WebAssembly.Memory))
    throw new TypeError("wasm: the artifact must export linear memory");
  return memory;
}

export async function loadWasm(bytes: Uint8Array<ArrayBuffer>) {
  return instantiateWasm(await WebAssembly.compile(bytes));
}

export async function instantiateWasm(module: WebAssembly.Module) {
  if (WebAssembly.Module.imports(module).length > 0)
    throw new Error("wasm: the freestanding artifact must not require host imports");
  const instance = await WebAssembly.instantiate(module);
  const memory = linearMemory(instance.exports);

  function invoke(name: string, ...arguments_: number[]): number {
    const operation = instance.exports[name];
    if (!isCall(operation)) throw new Error(`wasm: missing function export ${name}`);
    // JS exposes i32 results as signed numbers, including valid pointers above the signed range.
    return operation(...arguments_) >>> 0;
  }

  function request<Result>(input: Uint8Array, operation: (buffer: number) => Result): Result {
    if (input.byteLength > 0xffff_ffff)
      throw new RangeError("wasm: a request must fit the artifact's wasm32 address space");
    const handle = invoke("pjr_allocate", input.byteLength);
    if (handle === 0) throw new Error("wasm: request-buffer allocation failed");
    let result: Result;
    let released = false;
    try {
      new Uint8Array(memory.buffer, invoke("pjr_pointer", handle), input.byteLength).set(input);
      result = operation(handle);
    } finally {
      // A failed call keeps its original cause; a successful call also checks cleanup's verdict.
      released = invoke("pjr_release", handle) === 1;
    }
    if (!released) throw new Error("wasm: request-buffer release failed");
    return result;
  }

  function exchange(input: Uint8Array, operation: (buffer: number) => number): Uint8Array {
    return request(input, (handle) => {
      if (operation(handle) === 0) throw new Error("wasm: the byte-buffer operation failed");
      // Execution may grow memory; copy from a fresh view before the request owner releases it.
      return new Uint8Array(
        memory.buffer,
        invoke("pjr_pointer", handle),
        invoke("pjr_length", handle),
      ).slice();
    });
  }

  // Parser and stream handles remain explicit: callers release those longer-lived owners in
  // finally, while every exchange owns and releases only its temporary request/response buffer.
  return { memory, invoke, request, exchange };
}
