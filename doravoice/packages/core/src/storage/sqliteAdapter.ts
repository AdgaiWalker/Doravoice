import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import {
  SQLITE_DDL,
  SQLITE_PRAGMAS,
  type SqliteAdapter,
  type SqliteBindValue,
  type SqliteStatement,
} from '../types/sqlite.ts';
import { acquireProcessLockSafe, ensurePrivateDirSafe } from './privacyBridge.ts';

interface RawStatement {
  run(...params: SqliteBindValue[]): { changes?: number | bigint; lastInsertRowid?: number | bigint };
  get(...params: SqliteBindValue[]): unknown;
  all(...params: SqliteBindValue[]): unknown[];
}

interface RawDatabase {
  exec(sql: string): void;
  prepare(sql: string): RawStatement;
  close(): void;
  transaction?<T>(fn: () => T): () => T;
}

function chmodPrivateFile(filePath: string): void {
  try {
    if (fs.existsSync(filePath)) {
      fs.chmodSync(filePath, 0o600);
    }
  } catch {
    // Ignore on platforms without POSIX chmod
  }
}

export function openSqliteAdapter(dbPath: string): SqliteAdapter {
  const isMemory = dbPath === ':memory:' || dbPath.startsWith('file::memory:');
  if (!isMemory) {
    ensurePrivateDirSafe(path.dirname(dbPath));
  }

  const req = createRequire(import.meta.url);
  const isBun = typeof (globalThis as { Bun?: unknown }).Bun !== 'undefined';

  let rawDb: RawDatabase;
  if (isBun) {
    const bunSqlite = req('bun:sqlite') as { Database: new (p: string) => RawDatabase };
    rawDb = new bunSqlite.Database(dbPath);
  } else {
    const nodeSqliteName = 'node:' + 'sqlite';
    const nodeSqlite = req(nodeSqliteName) as { DatabaseSync: new (p: string) => RawDatabase };
    rawDb = new nodeSqlite.DatabaseSync(dbPath);
  }

  // PRAGMA busy_timeout = 5000 MUST execute before WAL & DDL
  rawDb.exec(SQLITE_PRAGMAS[0]);

  const runInitPragmasAndDdl = () => {
    for (let i = 1; i < SQLITE_PRAGMAS.length; i++) {
      rawDb.exec(SQLITE_PRAGMAS[i]!);
    }
    rawDb.exec(SQLITE_DDL);
  };

  if (isMemory) {
    runInitPragmasAndDdl();
  } else {
    const releaseInitLock = acquireProcessLockSafe(`${dbPath}.init.lock`, 8000);
    try {
      runInitPragmasAndDdl();
    } finally {
      releaseInitLock();
    }
  }

  if (!isMemory) {
    chmodPrivateFile(dbPath);
    chmodPrivateFile(`${dbPath}-wal`);
    chmodPrivateFile(`${dbPath}-shm`);
  }

  let txDepth = 0;
  let savepointCounter = 0;

  return {
    exec(sql: string): void {
      rawDb.exec(sql);
    },

    prepare(sql: string): SqliteStatement {
      const stmt = rawDb.prepare(sql);
      return {
        run(...params: SqliteBindValue[]) {
          return stmt.run(...params);
        },
        get<T = Record<string, unknown>>(...params: SqliteBindValue[]): T | undefined {
          const row = stmt.get(...params);
          return row == null ? undefined : (row as T);
        },
        all<T = Record<string, unknown>>(...params: SqliteBindValue[]): T[] {
          return stmt.all(...params) as T[];
        },
      };
    },

    transaction<T>(fn: () => T): T {
      if (txDepth === 0) {
        if (isBun && typeof rawDb.transaction === 'function') {
          txDepth++;
          try {
            return rawDb.transaction(fn)();
          } finally {
            txDepth--;
          }
        }
        txDepth++;
        rawDb.exec('BEGIN IMMEDIATE');
        try {
          const res = fn();
          rawDb.exec('COMMIT');
          return res;
        } catch (err) {
          try {
            rawDb.exec('ROLLBACK');
          } catch {
            // Ignore rollback error
          }
          throw err;
        } finally {
          txDepth--;
        }
      }

      const sp = `dv_sp_${++savepointCounter}`;
      txDepth++;
      rawDb.exec(`SAVEPOINT ${sp}`);
      try {
        const res = fn();
        rawDb.exec(`RELEASE SAVEPOINT ${sp}`);
        return res;
      } catch (err) {
        try {
          rawDb.exec(`ROLLBACK TO SAVEPOINT ${sp}`);
          rawDb.exec(`RELEASE SAVEPOINT ${sp}`);
        } catch {
          // Ignore savepoint rollback error
        }
        throw err;
      } finally {
        txDepth--;
      }
    },

    close(): void {
      rawDb.close();
    },
  };
}
