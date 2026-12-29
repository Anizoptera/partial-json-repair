// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonShape, AzaJsonShapeType } from "./shape-trie";

/** JSON Schema has no `undefined`: a recovered one is left out of `type` and out of `required`. */
type SchemaType = Exclude<AzaJsonShapeType, "undefined">;

/**
 * A summary as a JSON Schema, for a caller who feeds the shape of found data to a validator, a code
 * generator or a model's structured output. It describes what was SEEN: `required` lists keys present
 * in every object at that path, `type` every type met there. Ranges are left out: a sample's lengths
 * are no rule, and a schema that turned them into `minLength`/`maxItems` would refuse the next record.
 * Its own module (HLD D5).
 */
export type AzaJsonShapeSchema = {
  type?: SchemaType | SchemaType[];
  properties?: Record<string, AzaJsonShapeSchema>;
  required?: string[];
  items?: AzaJsonShapeSchema;
};

const ORDER: readonly SchemaType[] = ["object", "array", "string", "number", "boolean", "null"];

/** Walks with an explicit stack, never recursion, so a deep shape cannot exhaust the host stack. */
export const shapeToJsonSchema = (shape: AzaJsonShape): AzaJsonShapeSchema => {
  const root: AzaJsonShapeSchema = {};
  const work: [AzaJsonShape, AzaJsonShapeSchema][] = [[shape, root]];
  for (let next = work.pop(); next !== undefined; next = work.pop()) {
    const [from, into] = next;
    const types = ORDER.filter((type) => (from.types[type] ?? 0) > 0);
    if (types.length === 1) into.type = types[0] as SchemaType;
    else if (types.length > 1) into.type = types;
    if (from.keys !== undefined) {
      // Null prototype: a recovered `__proto__` key is a property name like any other.
      const properties = Object.create(null) as Record<string, AzaJsonShapeSchema>;
      const required: string[] = [];
      const objects = from.types.object ?? 0;
      for (const key of Object.keys(from.keys)) {
        const child = from.keys[key] as AzaJsonShape;
        const schema: AzaJsonShapeSchema = {};
        properties[key] = schema;
        // A member holding `undefined` vanishes when the value is serialised, so it is no evidence
        // that the key is present.
        if (child.count - (child.types.undefined ?? 0) >= objects) required.push(key);
        work.push([child, schema]);
      }
      into.properties = properties;
      if (required.length > 0) into.required = required;
    }
    if (from.items !== undefined) {
      const items: AzaJsonShapeSchema = {};
      into.items = items;
      work.push([from.items, items]);
    }
  }
  return root;
};
