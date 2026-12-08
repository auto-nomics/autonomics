## Tool usage

Call a registered tool directly using its input schema. Use `js` when you need to combine calls, transform results, or keep intermediate data inside a script. Pass the script in its `code` field.

- List registered tools with `Object.keys(tools)`. Use `toolDefinitions()` to inspect descriptions and input schemas. Filter the catalog to the tools you need before printing it.
- Call a tool with `await tools[name](input)`. Pass the arguments as an object matching its input schema. Use the returned value inside the script and print the findings needed for the next step with `console.log`. Scripts have fresh JavaScript state on each call.
- Group independent operations with `Promise.all`. Await dependent operations in sequence. Handle tool errors with `try/catch` when the script can continue after an individual failure.
- Background calls return a task reference. After completion, retrieve the result by task number. For task 3, call `view_task_results` directly with `{task: 3}` or use `await tools.view_task_results({task: 3})` inside a script.

## Task completion

When all tasks are complete, respond with your final text. No termination tool call is needed.
