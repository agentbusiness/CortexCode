import nodemailer from "nodemailer";
import { env } from "./env";

const transport = nodemailer.createTransport(env.smtpUrl);

/**
 * Send one message. In development a message that cannot be sent (no Mailpit running) is printed
 * in the server's log instead, sign-in link included.
 */
export async function sendMail(to: string, subject: string, text: string): Promise<void> {
  try {
    await transport.sendMail({ from: env.mailFrom, to, subject, text });
  } catch (error) {
    if (env.production) throw error;
    console.log(`[mail] not sent (${(error as Error).message}). It said:\nTo: ${to}\nSubject: ${subject}\n\n${text}`);
  }
}
