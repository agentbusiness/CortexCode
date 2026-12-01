import smtplib
from email.message import EmailMessage

from app.settings import MAIL_FROM, PRODUCTION, SMTP_HOST, SMTP_PASSWORD, SMTP_PORT, SMTP_USER


def send_mail(to: str, subject: str, text: str) -> None:
    """Send one message. In development a message that cannot be sent (no Mailpit running) is
    printed in the server's log instead, sign-in link included."""
    message = EmailMessage()
    message["From"] = MAIL_FROM
    message["To"] = to
    message["Subject"] = subject
    message.set_content(text)
    try:
        with smtplib.SMTP(SMTP_HOST, SMTP_PORT, timeout=10) as smtp:
            if SMTP_USER:
                smtp.starttls()
                smtp.login(SMTP_USER, SMTP_PASSWORD)
            smtp.send_message(message)
    except OSError as error:
        if PRODUCTION:
            raise
        print(f"[mail] not sent ({error}). It said:\nTo: {to}\nSubject: {subject}\n\n{text}", flush=True)
