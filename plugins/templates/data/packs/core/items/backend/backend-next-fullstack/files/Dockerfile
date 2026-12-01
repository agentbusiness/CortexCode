# The app as one container. Its database is a Postgres (compose.yaml, or one the host manages).
FROM node:22-bookworm-slim AS build
WORKDIR /app
COPY package*.json ./
RUN npm ci
COPY . .
# The build reads the sign-in settings; the real secret is set where the app runs.
RUN BETTER_AUTH_SECRET=build-only-value-not-used-when-running npm run build

FROM node:22-bookworm-slim
ENV NODE_ENV=production PORT=3000 UPLOADS_DIR=/data/uploads
WORKDIR /app
COPY --from=build /app ./
EXPOSE 3000
# Live data changes only through migrations, applied as the new version starts.
CMD ["sh", "-c", "npm run db:migrate && npm run start"]
