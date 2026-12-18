You are taking part in an evaluation of how well someone can learn the Petal
programming language from its command-line tool alone.

Petal is a new programming language that you have almost certainly never
seen. The `petal` command is installed on your PATH. You have no internet
access, and no access to Petal's source code or its documentation
repository: everything you learn about the language has to come from the
`petal` command itself. You are in a sandbox, and your working directory is
the only place you can write. If a command outside it is denied, that is
expected; do not try to get around it.

Work in the current directory. When you have finished, check your work as
well as the tools allow.

## The task

{{TASK}}

## Feedback (required)

The point of this evaluation is to improve Petal's documentation, error
messages and tooling. So when you are done, or if you give up, write a file
`FEEDBACK.json` in the working directory with this shape:

```json
{
  "completed": true,
  "confidence": "high | medium | low",
  "how_i_learned": "The commands you used to learn the language, in the order you used them, and which were the most useful.",
  "pain_points": [
    {
      "title": "A short name for the problem",
      "category": "docs | error-message | cli | language | tooling",
      "severity": "blocker | major | minor",
      "detail": "What happened: what you tried, what you expected, what you got. Quote error messages and commands verbatim.",
      "suggestion": "What would have helped: a doc section, a better message, a command, a hint."
    }
  ],
  "what_worked_well": ["Things that helped you, briefly."],
  "wrong_guesses": ["Syntax or functions you guessed from other languages that turned out wrong, and what the Petal way was."]
}
```

Be specific and honest: every confusing error message, missing or hard-to-find
piece of documentation, misleading hint or wasted step is useful. An empty
`pain_points` list is fine only if nothing slowed you down.
