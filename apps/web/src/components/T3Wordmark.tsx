import type { SVGProps } from "react";

export function T3Wordmark(props: SVGProps<SVGSVGElement>) {
  return (
    <svg {...props} viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg">
      <path
        d="M16.5 15.1a6.9 6.9 0 0 1-7.1-9.8 7.7 7.7 0 1 0 9.3 9.3 7 7 0 0 1-2.2.5Z"
        fill="currentColor"
      />
      <path d="m16.2 3 .8 2.7 2.7.8-2.7.8-.8 2.7-.8-2.7-2.7-.8 2.7-.8.8-2.7Z" fill="currentColor" />
    </svg>
  );
}
