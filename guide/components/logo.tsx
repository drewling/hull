import icon from '@/app/icon.png';

// Logomark beside the Hull wordmark (same lettering as website/img/hull-wordmark.svg). "Hull" stays the link's accessible name.
export function Logo() {
  return (
    <span className="inline-flex items-center gap-2.5">
      {/* eslint-disable-next-line @next/next/no-img-element */}
      <img src={icon.src} alt="" width={24} height={24} />
      <svg aria-hidden="true" viewBox="0 0 46 18" className="h-4 w-auto" fill="none" stroke="currentColor" strokeWidth="3.4">
        <path d="M1.7 0V18M11.7 0V18M1.7 9H11.7M18.2 5V12A5 4.3 0 0 0 23.2 16.3A5 4.3 0 0 0 28.2 12V5M28.2 5V18M35.8 0V18M43.5 0V18" />
      </svg>
      <span className="sr-only">Hull</span>
    </span>
  );
}
