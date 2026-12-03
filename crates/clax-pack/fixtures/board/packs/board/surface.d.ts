/** A kanban board. Cards have exactly one column. Never delete a card: archive it. */
declare const board: {
  /** Every card that is not archived. @read */
  cards(): Promise<Card[]>;
  /** Moves a card to a column, within the column's work-in-progress limit. @write @throws not_found @throws wip_limit @throws conflict */
  move(id: string, to: string): Promise<Card>;
  /** The IDs of the cards the viewer has selected now. @read */
  selection(): Promise<string[]>;
  /** Asks the viewer in the page. @read @waits @throws declined */
  ask(question: string, choices?: string[]): Promise<Instruction>;
  /** A column's name is its document ID; columns are shown by `position`. */
  columns: {
    /** Every column, in order, with its work-in-progress limit when it has one. @read */
    list(): Promise<Column[]>;
  };
};
interface Card {
  id: string;
  title: string;
  column: string;
}
interface Column {
  name: string;
  /** The most cards the column may hold; none when left out. */
  wip_limit?: Int;
}
interface Kinds {
  /**
   * The request is a task about the board, in the person's words.
   * @allow board.*
   */
  task(request: Task, message?: Followup): Outcome;
}
interface Task {
  ask: Instruction;
  cards?: string[];
}
interface Followup {
  ask: Instruction;
}
interface Outcome {
  summary: string;
  moved: string[];
}
