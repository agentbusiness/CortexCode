import Phaser from "phaser";

const SPEED = 240;

export class Play extends Phaser.Scene {
  private player!: Phaser.GameObjects.Rectangle;
  private cursors!: Phaser.Types.Input.Keyboard.CursorKeys;

  constructor() {
    super("play");
  }

  preload(): void {
    // Load pictures and sounds from public/assets/ here, e.g. this.load.image("key", "assets/file.png").
  }

  create(): void {
    this.player = this.add.rectangle(400, 300, 32, 32, 0x4fd1c5);
    this.physics.add.existing(this.player);
    (this.player.body as Phaser.Physics.Arcade.Body).setCollideWorldBounds(true);
    this.cursors = this.input.keyboard!.createCursorKeys();
  }

  update(): void {
    const body = this.player.body as Phaser.Physics.Arcade.Body;
    body.setVelocity(0);
    if (this.cursors.left.isDown) body.setVelocityX(-SPEED);
    else if (this.cursors.right.isDown) body.setVelocityX(SPEED);
    if (this.cursors.up.isDown) body.setVelocityY(-SPEED);
    else if (this.cursors.down.isDown) body.setVelocityY(SPEED);
  }
}
