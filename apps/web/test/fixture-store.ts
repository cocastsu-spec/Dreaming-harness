import { useSyncExternalStore } from "react";

export function makeFixtureStore<A>(initial: A) {
  let current = initial;
  const changes = new EventTarget();
  const subscribe = (notify: () => void) => {
    changes.addEventListener("change", notify);
    return () => changes.removeEventListener("change", notify);
  };
  const snapshot = () => current;
  return {
    useValue: () => useSyncExternalStore(subscribe, snapshot),
    set(value: A) {
      current = value;
      changes.dispatchEvent(new Event("change"));
    },
  };
}
