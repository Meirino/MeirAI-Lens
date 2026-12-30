interface Props {
  size?: number;
  className?: string;
}

/**
 * MeirAI Lens mark: an aperture ring with a stylized "M" and a small lens
 * flare. Matches the desktop icon set found in src-tauri/icons/source.png.
 */
export function BrandMark({ size = 20, className }: Props) {
  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      focusable="false"
    >
      <circle cx="12" cy="12" r="8.4" stroke="currentColor" strokeWidth="1.6" />
      <path
        d="M8.1 15.6V8.9l3.9 4.1 3.9-4.1v6.7"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <circle cx="18.9" cy="6.1" r="1.55" fill="#ff5c8a" />
    </svg>
  );
}
