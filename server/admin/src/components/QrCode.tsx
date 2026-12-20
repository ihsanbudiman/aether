import { useMemo } from "react";
import qrcode from "qrcode-generator";

interface Props {
  secret: string;
  accountLabel: string;
}

export function QrCode({ secret, accountLabel }: Props) {
  const { size, path } = useMemo(() => {
    const qr = qrcode(0, "M");
    const label = encodeURIComponent(accountLabel.replaceAll(":", "-"));
    qr.addData(`otpauth://totp/Aether:${label}?secret=${secret}&issuer=Aether&digits=6&period=30`);
    qr.make();
    const count = qr.getModuleCount();
    let d = "";
    for (let y = 0; y < count; y++) {
      for (let x = 0; x < count; x++) {
        if (qr.isDark(y, x)) d += `M${x} ${y}h1v1h-1z`;
      }
    }
    return { size: count, path: d };
  }, [secret, accountLabel]);

  return (
    <svg
      className="qr-code"
      role="img"
      aria-label="Authenticator QR code"
      viewBox={`-3 -3 ${size + 6} ${size + 6}`}
    >
      <path d={path} fill="#111111" />
    </svg>
  );
}
