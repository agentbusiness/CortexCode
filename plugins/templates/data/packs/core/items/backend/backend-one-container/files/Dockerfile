# The app as one container: the API in server/ hands out the built pages from dist/.
FROM node:22-bookworm-slim AS build
WORKDIR /app
COPY . .
# The pages, when the project has them (a package.json with a build script at the root).
RUN if [ -f package.json ]; then npm ci && npm run build --if-present; fi && mkdir -p dist
RUN cd server && npm ci --omit=dev

FROM node:22-bookworm-slim
ENV NODE_ENV=production PORT=3001 STATIC_DIR=/app/dist DATABASE_FILE=/data/app.db UPLOADS_DIR=/data/uploads
WORKDIR /app/server
COPY --from=build /app/server ./
COPY --from=build /app/dist /app/dist
EXPOSE 3001
CMD ["npm", "start"]
