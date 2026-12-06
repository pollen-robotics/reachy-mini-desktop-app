import { SvgIcon } from '@mui/material';

/** Motor-state glyph for the viewport, drawn on the same outline as the other controls. */
export default function ReachyHeadIcon({ asleep }: { asleep: boolean }) {
  return (
    <SvgIcon viewBox="0 0 32 32" data-state={asleep ? 'asleep' : 'awake'} sx={{ fontSize: 28 }}>
      <g
        fill="none"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        {asleep ? (
          <>
            <path d="M8.5 13.5C7 9.6 4.5 8.9 2.4 12.7M22.5 13.2c2.1-3.2 4.5-2.1 6.4 1.1" />
            {/* Three rising z's stay legible without a font dependency. */}
            <path
              strokeWidth="1.35"
              d="M10.6 7.5h3.3l-3.3 3h3.3m2.1-5.5h3.7L16 8.6h3.7M22 1.9h4.2L22 6h4.2"
            />
          </>
        ) : (
          <path d="m8.5 13.6-2.9-9.3m1 5.3 2.1-.6m13.9 4.3 3-10.2m-3.5 6.1 2.2.6" />
        )}
        <path d="M4 18.7c0-3.2 1.7-5.2 5.1-5.6l12.9-.6c3.4-.1 5.5 1.6 5.8 4.5l.3 5.6c.2 3.1-1.7 5.1-5 5.5l-12.9.7c-3.4.1-5.6-1.6-5.9-4.6Z" />
        {asleep ? (
          <path d="M7.6 20.2q2.7 3.6 5.6-.2m5.2-.4q2.6 3.4 5.3-.2" />
        ) : (
          <>
            <circle cx="10.7" cy="20.7" r="3.3" />
            <circle cx="21.4" cy="20" r="2.8" />
            <path d="m14 20.5 4.6-.3" />
          </>
        )}
      </g>
    </SvgIcon>
  );
}
